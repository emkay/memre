//! Full-text search over notes, backed by an in-memory tantivy index that is
//! rebuilt from the files at startup.

use crate::note::Note;
use anyhow::Result;
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, Occur, Query, QueryParser, TermQuery};
use tantivy::schema::{Field, IndexRecordOption, STORED, STRING, Schema, TEXT, Value};
use tantivy::snippet::SnippetGenerator;
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term, doc};

pub struct SearchIndex {
    reader: IndexReader,
    parser: QueryParser,
    writer: IndexWriter,
    id: Field,
    title: Field,
    body: Field,
    tags: Field,
}

pub struct Hit {
    pub id: String,
    pub score: f32,
    /// HTML with matched terms in `<b>`.
    pub snippet: String,
}

impl SearchIndex {
    pub fn new() -> Result<Self> {
        let mut sb = Schema::builder();
        let id = sb.add_text_field("id", STRING | STORED);
        let title = sb.add_text_field("title", TEXT | STORED);
        let body = sb.add_text_field("body", TEXT | STORED);
        // One untokenised value per tag, so filters match tags exactly.
        let tags = sb.add_text_field("tags", STRING);
        let index = Index::create_in_ram(sb.build());
        let writer = index.writer_with_num_threads(1, 15_000_000)?;
        let reader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
        let mut parser = QueryParser::for_index(&index, vec![title, body, tags]);
        parser.set_field_boost(title, 3.0);
        parser.set_field_boost(tags, 2.0);
        Ok(Self { reader, parser, writer, id, title, body, tags })
    }

    /// Add or replace a note. Call [`commit`](Self::commit) afterwards.
    pub fn upsert(&mut self, note: &Note) -> Result<()> {
        self.writer.delete_term(Term::from_field_text(self.id, &note.id));
        let mut doc = doc!(
            self.id => note.id.clone(),
            self.title => note.title.clone(),
            self.body => note.plain_text.clone(),
        );
        for tag in &note.tags {
            doc.add_text(self.tags, tag);
        }
        self.writer.add_document(doc)?;
        Ok(())
    }

    pub fn remove(&mut self, id: &str) {
        self.writer.delete_term(Term::from_field_text(self.id, id));
    }

    pub fn commit(&mut self) -> Result<()> {
        self.writer.commit()?;
        self.reader.reload()?;
        Ok(())
    }

    /// Best `limit` matches for `query` among notes carrying every tag in `tags`
    /// (already normalised).
    pub fn search(&self, query: &str, tags: &[String], limit: usize) -> Result<Vec<Hit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let searcher = self.reader.searcher();
        // Lenient: half-typed queries like `foo:` or `"bar` still search.
        let (parsed, _errors) = self.parser.parse_query_lenient(query);
        let query: Box<dyn Query> = if tags.is_empty() {
            parsed
        } else {
            let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, parsed)];
            for tag in tags {
                let term = Term::from_field_text(self.tags, tag);
                clauses.push((Occur::Must, Box::new(TermQuery::new(term, IndexRecordOption::Basic))));
            }
            Box::new(BooleanQuery::new(clauses))
        };
        let top = searcher.search(&query, &TopDocs::with_limit(limit).order_by_score())?;
        let mut snippets = SnippetGenerator::create(&searcher, &*query, self.body)?;
        snippets.set_max_num_chars(180);

        let mut hits = Vec::with_capacity(top.len());
        for (score, addr) in top {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let Some(id) = doc.get_first(self.id).and_then(|v| v.as_str()) else { continue };
            hits.push(Hit {
                id: id.to_string(),
                score,
                snippet: snippets.snippet_from_doc(&doc).to_html(),
            });
        }
        Ok(hits)
    }
}

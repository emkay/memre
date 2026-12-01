//! Full-text search over notes, backed by an in-memory tantivy index that is
//! rebuilt from the files at startup.

use crate::note::Note;
use anyhow::Result;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{Field, STORED, STRING, Schema, TEXT, Value};
use tantivy::snippet::SnippetGenerator;
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term, doc};

pub struct SearchIndex {
    index: Index,
    reader: IndexReader,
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
        let tags = sb.add_text_field("tags", TEXT);
        let index = Index::create_in_ram(sb.build());
        let writer = index.writer_with_num_threads(1, 15_000_000)?;
        let reader = index.reader_builder().reload_policy(ReloadPolicy::Manual).try_into()?;
        Ok(Self { index, reader, writer, id, title, body, tags })
    }

    /// Add or replace a note. Call [`commit`](Self::commit) afterwards.
    pub fn upsert(&mut self, note: &Note) -> Result<()> {
        self.writer.delete_term(Term::from_field_text(self.id, &note.id));
        self.writer.add_document(doc!(
            self.id => note.id.clone(),
            self.title => note.title.clone(),
            self.body => note.plain_text.clone(),
            self.tags => note.tags.join(" "),
        ))?;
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

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Hit>> {
        let searcher = self.reader.searcher();
        let mut parser = QueryParser::for_index(&self.index, vec![self.title, self.body, self.tags]);
        parser.set_field_boost(self.title, 3.0);
        parser.set_field_boost(self.tags, 2.0);
        // Lenient: half-typed queries like `foo:` or `"bar` still search.
        let (query, _errors) = parser.parse_query_lenient(query);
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

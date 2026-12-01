import { defineConfig } from 'vite'

// `npm run dev` proxies the API to a running `memre serve` (default port 7878).
export default defineConfig({
  server: {
    proxy: {
      '/api': { target: 'http://127.0.0.1:7878', changeOrigin: false },
    },
  },
  build: { outDir: 'dist', emptyOutDir: true },
})

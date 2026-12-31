import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';

// GITHUB_PAGES_BASE allows deploying at /<repo>/ on github.io while keeping `/` locally.
export default defineConfig({
  base: process.env.GITHUB_PAGES_BASE ?? '/',
  plugins: [tailwindcss(), svelte()],
});

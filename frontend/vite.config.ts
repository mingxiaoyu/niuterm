import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import { readFileSync } from 'node:fs'
import { fileURLToPath, URL } from 'node:url'

const appVersion =
  process.env.PKG_VERSION || readFileSync(fileURLToPath(new URL('../VERSION', import.meta.url)), 'utf8').trim()
const passwordSaveEnabled = process.env.NIUTERM_DISABLE_PASSWORD_SAVE !== '1'

export default defineConfig({
  plugins: [vue()],
  define: {
    __APP_VERSION__: JSON.stringify(appVersion),
    __PASSWORD_SAVE_ENABLED__: JSON.stringify(passwordSaveEnabled),
  },
  // Fixed gateway prefix per fnOS unified gateway docs (/app/<appname>/).
  base: '/app/niuterm/',
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    assetsDir: 'assets',
    sourcemap: false,
    target: 'es2022',
  },
})

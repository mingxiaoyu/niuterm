/// <reference types="vite/client" />

declare const __APP_VERSION__: string
declare const __PASSWORD_SAVE_ENABLED__: boolean

declare module '*.vue' {
  import type { DefineComponent } from 'vue'
  const component: DefineComponent<object, object, unknown>
  export default component
}

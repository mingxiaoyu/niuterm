import { createApp } from 'vue'
import { createPinia } from 'pinia'
import App from './App.vue'
import { initPlatformLocale } from './i18n'
import './styles/main.css'

createApp(App).use(createPinia()).mount('#app')
void initPlatformLocale()

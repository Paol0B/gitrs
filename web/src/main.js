import './theme';
import Vue from 'vue';
import '@gitlab/ui/dist/index.css';
import './styles.css';
import App from './App.vue';
import { onReauth } from './api';
import router from './router';
import { loadSession, session } from './session';

Vue.config.productionTip = false;
onReauth(() => import('./reauth').then((m) => m.reauth()));

loadSession()
  .catch((e) => {
    session.error = `Could not reach the server: ${e.message}`;
  })
  .finally(() => {
    new Vue({ router, render: (h) => h(App) }).$mount('#app');
  });

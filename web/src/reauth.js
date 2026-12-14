import Vue from 'vue';
import Reauth from './components/Reauth.vue';

let open = null;

// Asks the signed-in user to prove who they are, before a change of credentials. Resolves true once
// the server accepted the proof; requests refused at the same time share one dialog.
export function reauth() {
  if (!open) {
    open = new Promise((resolve) => {
      const vm = new Vue({
        render: (h) =>
          h(Reauth, {
            on: {
              done: (ok) => {
                open = null;
                resolve(ok);
                vm.$destroy();
                vm.$el.remove();
              },
            },
          }),
      }).$mount();
      document.body.appendChild(vm.$el);
    });
  }
  return open;
}

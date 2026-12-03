import Vue from 'vue';
import { GlModal } from '@gitlab/ui';

let seq = 0;

// Promise-based confirmation dialog: resolves true when the primary action is clicked.
export function confirmAction({ title, body, ok = 'Confirm', danger = true }) {
  return new Promise((resolve) => {
    let result = false;
    seq += 1;
    const vm = new Vue({
      data: { visible: true },
      render(h) {
        return h(
          GlModal,
          {
            props: {
              modalId: `confirm-${seq}`,
              title,
              visible: this.visible,
              size: 'sm',
              actionPrimary: { text: ok, attributes: { variant: danger ? 'danger' : 'confirm' } },
              actionCancel: { text: 'Cancel' },
            },
            on: {
              change: (v) => {
                this.visible = v;
              },
              primary: () => {
                result = true;
              },
              hidden: () => {
                resolve(result);
                vm.$destroy();
                vm.$el.remove();
              },
            },
          },
          [h('p', body)],
        );
      },
    }).$mount();
    document.body.appendChild(vm.$el);
  });
}

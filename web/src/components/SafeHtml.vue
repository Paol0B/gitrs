<template>
  <!-- The only v-html in the app: input always goes through DOMPurify first. -->
  <component :is="tag" v-html="clean" @click="follow" @change="toggleTask" />
</template>

<script>
import DOMPurify from 'dompurify';

const TASK = 'input.task-list-item-checkbox';

export default {
  name: 'SafeHtml',
  props: {
    html: { type: String, default: '' },
    tag: { type: String, default: 'div' },
    // Enables the task list checkboxes of rendered markdown; clicks emit "toggle-task" {index, checked, box}.
    tasks: { type: Boolean, default: false },
  },
  computed: {
    clean() {
      if (!this.tasks) return DOMPurify.sanitize(this.html);
      const body = DOMPurify.sanitize(this.html, { RETURN_DOM: true });
      body.querySelectorAll(TASK).forEach((box) => box.removeAttribute('disabled'));
      return body.innerHTML;
    },
  },
  methods: {
    // The index is the box's position among the task boxes of this block (the server's document order).
    toggleTask(e) {
      if (!this.tasks || !e.target.matches(TASK)) return;
      const index = [...this.$el.querySelectorAll(TASK)].indexOf(e.target);
      this.$emit('toggle-task', { index, checked: e.target.checked, box: e.target });
    },
    // Same-origin links in rendered markdown navigate inside the SPA.
    follow(e) {
      const a = e.target.closest && e.target.closest('a[href]');
      if (!a || a.target || e.ctrlKey || e.metaKey || e.shiftKey || e.button) return;
      const url = new URL(a.href, window.location.href);
      if (url.origin !== window.location.origin || /^\/(api|-\/project|-\/auth)\//.test(url.pathname) || /\/uploads\//.test(url.pathname)) return;
      if (url.pathname === window.location.pathname && url.hash) return;
      e.preventDefault();
      this.$router.push(`${url.pathname}${url.search}${url.hash}`).catch(() => {});
    },
  },
};
</script>

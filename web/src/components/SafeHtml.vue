<template>
  <!-- The only v-html in the app: input always goes through DOMPurify first. -->
  <component :is="tag" v-html="clean" @click="follow" />
</template>

<script>
import DOMPurify from 'dompurify';

export default {
  name: 'SafeHtml',
  props: {
    html: { type: String, default: '' },
    tag: { type: String, default: 'div' },
  },
  computed: {
    clean() {
      return DOMPurify.sanitize(this.html);
    },
  },
  methods: {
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

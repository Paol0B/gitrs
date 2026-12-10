<template>
  <gl-filtered-search-token v-bind="$attrs" :config="cfg" :value="value" :available-tokens="tokens" v-on="$listeners" />
</template>

<script>
import { GlFilteredSearchToken } from '@gitlab/ui';

// Suggestion row: optional emoji, the title and a muted hint (e.g. the user's name, "closed").
const Option = {
  functional: true,
  props: { option: { type: Object, required: true } },
  render: (h, { props: { option: o } }) => h('span', [o.emoji ? `${o.emoji} ` : '', o.title, o.hint ? h('span', { class: 'gl-ml-2 gl-text-subtle' }, o.hint) : null]),
};

// GlFilteredSearchToken with suggestions that follow the typed text. Token config (FilterBar
// `tokens`): GlFilteredSearch's fields plus `defaults` (special values such as None / Any),
// `fetch(term)` → [{value, title, hint?, emoji?}] and `freeText` (offer the typed text as a value).
export default {
  name: 'FilterToken',
  components: { GlFilteredSearchToken },
  inheritAttrs: false,
  props: {
    config: { type: Object, required: true },
    value: { type: Object, default: () => ({ operator: '', data: '' }) },
    availableTokens: { type: Array, default: () => [] },
  },
  data: () => ({ found: [], timer: null, seq: 0 }),
  computed: {
    term() {
      return String(this.value.data || '').trim().replace(/^["']|["']$/g, '');
    },
    cfg() {
      const t = this.term.toLowerCase();
      const defaults = (this.config.defaults || []).filter((d) => d.toLowerCase().includes(t)).map((d) => ({ value: d, title: d }));
      const options = [...defaults, ...this.found].map((o) => (o.hint || o.emoji ? { ...o, component: Option } : o));
      if (this.config.freeText && this.term && !options.some((o) => o.value === this.term)) options.unshift({ value: this.term, title: this.term });
      return { ...this.config, options };
    },
    // The parent's token list, with this token's config swapped for the one carrying the options.
    tokens() {
      return this.availableTokens.map((t) => (t === this.config ? this.cfg : t));
    },
  },
  watch: {
    term: { handler: 'search', immediate: true },
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    search() {
      if (!this.config.fetch) return;
      clearTimeout(this.timer);
      this.timer = setTimeout(async () => {
        const seq = ++this.seq;
        const found = await Promise.resolve(this.config.fetch(this.term)).catch(() => []);
        if (seq === this.seq) this.found = found;
      }, 200);
    },
  },
};
</script>

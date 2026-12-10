<template>
  <span v-if="glyph || (showBusy && busy)" class="gl-inline-flex gl-items-center gl-gap-1">
    <span v-if="glyph" class="gl-cursor-default" :title="current.message || ''" role="img" :aria-label="`Status: ${current.message || name}`">{{ glyph }}</span>
    <span v-if="showBusy && busy" class="gl-text-subtle">(Busy)</span>
  </span>
</template>

<script>
import { emojis } from '../emojis';
import { isBusy, statusEmoji } from '../identity';
import { loadStatus, statusOf } from '../userStatus';

// A user's status emoji, with the message as tooltip. Pass `status`, or `user` to fetch it (cached per page load).
export default {
  name: 'StatusEmoji',
  props: {
    user: { type: Object, default: null },
    status: { type: Object, default: null },
    showBusy: { type: Boolean, default: false },
  },
  data: () => ({ list: null }),
  computed: {
    current() {
      return this.status || (this.user && statusOf(this.user.id)) || null;
    },
    name() {
      return statusEmoji(this.current);
    },
    busy() {
      return isBusy(this.current);
    },
    glyph() {
      if (!this.name || !this.list) return '';
      const e = this.list.find((x) => x.name === this.name || (x.aliases || []).includes(this.name));
      return e ? e.emoji : '';
    },
  },
  watch: {
    user: {
      immediate: true,
      handler(u) {
        if (!this.status && u) loadStatus(u.id);
      },
    },
    name: {
      immediate: true,
      handler(n) {
        if (n && !this.list) emojis().then((l) => (this.list = l), () => {});
      },
    },
  },
};
</script>

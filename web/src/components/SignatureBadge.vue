<template>
  <span>
    <span :id="id" tabindex="0" class="gl-inline-flex gl-cursor-default" :aria-label="`${info.label} signature`">
      <gl-badge :variant="info.variant" :icon="info.verified ? 'check-circle' : 'status-alert'">{{ info.label }}</gl-badge>
    </span>
    <gl-popover :target="id" :title="`${info.label} commit`">
      <p class="gl-mb-3">{{ info.text }}</p>
      <dl class="gl-m-0 gl-grid gl-grid-cols-[auto_1fr] gl-gap-x-3 gl-gap-y-2 gl-text-sm">
        <dt class="gl-font-bold">Signed by</dt>
        <dd class="gl-m-0"><user-link :user="signature.user" :size="16" :fallback="fallback" /></dd>
        <dt class="gl-font-bold">Type</dt>
        <dd class="gl-m-0">{{ info.type }}</dd>
        <template v-if="info.key">
          <dt class="gl-font-bold">{{ info.keyLabel }}</dt>
          <dd class="gl-m-0 gl-break-all gl-font-monospace">{{ info.key }}</dd>
        </template>
      </dl>
    </gl-popover>
  </span>
</template>

<script>
import { GlBadge, GlPopover } from '@gitlab/ui';
import { signatureInfo } from '../identity';
import UserLink from './UserLink.vue';

// "Verified" / "Unverified" badge of a signed commit, from GET /-/projects/:id/commit_signatures.
export default {
  name: 'SignatureBadge',
  components: { GlBadge, GlPopover, UserLink },
  props: { signature: { type: Object, required: true } },
  computed: {
    id() {
      return `signature-${this._uid}`;
    },
    info() {
      return signatureInfo(this.signature);
    },
    fallback() {
      return this.signature.gpg_key_user_name || 'Unknown user';
    },
  },
};
</script>

<template>
  <div class="app-card-header gl-flex-wrap gl-font-normal">
    <file-icon :name="name" />
    <span class="gl-min-w-0 gl-break-all gl-font-bold">{{ name }}</span>
    <span v-if="size" class="gl-text-sm gl-text-subtle">{{ size }}</span>
    <slot />
    <gl-disclosure-dropdown :items="items" icon="ellipsis_v" toggle-text="File actions" text-sr-only no-caret category="tertiary" size="small" placement="bottom-end" class="gl-ml-auto" />
  </div>
</template>

<script>
import { GlDisclosureDropdown } from '@gitlab/ui';
import FileIcon from './FileIcon.vue';

// Header of a file card (blob, blame): its actions sit in one menu, not in a row of buttons.
export default {
  name: 'FileHeader',
  components: { FileIcon, GlDisclosureDropdown },
  props: {
    name: { type: String, required: true },
    size: { type: String, default: '' },
    items: { type: Array, required: true },
  },
};
</script>

<template>
  <div>
    <div v-for="b in blocks" :key="b.title" class="gl-mb-4">
      <p class="gl-mb-2 gl-font-bold">{{ b.title }}</p>
      <div class="gl-relative">
        <pre class="gl-mb-0 gl-whitespace-pre-wrap gl-break-all gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-bg-subtle gl-p-4 gl-pr-9">{{ b.code }}</pre>
        <gl-clipboard-button :text="b.code" :title="`Copy: ${b.title}`" size="small" category="tertiary" class="gl-absolute gl-right-2 gl-top-2" />
      </div>
    </div>
  </div>
</template>

<script>
import { GlClipboardButton } from '@gitlab/ui';

// Titled commands or config snippets, each with a copy button: blocks [{title, code}].
export default {
  name: 'CommandBlocks',
  components: { GlClipboardButton },
  props: { blocks: { type: Array, required: true } },
};
</script>

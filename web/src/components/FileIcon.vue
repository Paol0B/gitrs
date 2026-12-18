<template>
  <gl-icon v-if="folder" :name="open ? 'folder-open' : 'folder'" variant="current" :size="size" class="folder-icon" />
  <svg v-else class="file-icon" :width="size" :height="size" aria-hidden="true"><use :href="`${sprite}#${icon}`" /></svg>
</template>

<script>
import { GlIcon } from '@gitlab/ui';
import sprite from '@gitlab/svgs/dist/file_icons/file_icons.svg?url';
import { fileIcon } from '../fileIcons';

// The icon of a file by its name, or of a folder.
export default {
  name: 'FileIcon',
  components: { GlIcon },
  props: {
    name: { type: String, default: '' },
    folder: { type: Boolean, default: false },
    open: { type: Boolean, default: false },
    size: { type: Number, default: 16 },
  },
  data: () => ({ sprite }),
  computed: {
    icon() {
      return fileIcon(this.name);
    },
  },
};
</script>

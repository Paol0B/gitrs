<template>
  <gl-modal :visible="value" modal-id="help-modal" title="Help" size="sm" :action-cancel="{ text: 'Close' }" @change="$emit('input', $event)">
    <p class="gl-mb-2">
      <strong>gitrs</strong> {{ session.version }}
    </p>
    <p class="gl-text-subtle">Self-hosted Git service with a GitLab-compatible API (v4).</p>
    <h3 class="gl-heading-5 gl-mt-5">Keyboard shortcuts</h3>
    <table class="gl-w-full">
      <tbody>
        <tr v-for="s in shortcuts" :key="s.key">
          <td class="gl-w-10 gl-whitespace-nowrap gl-py-2 gl-pr-3"><kbd>{{ s.key }}</kbd></td>
          <td class="gl-py-2">{{ s.text }}</td>
        </tr>
      </tbody>
    </table>
  </gl-modal>
</template>

<script>
import { GlModal } from '@gitlab/ui';
import { session } from '../session';

export default {
  name: 'HelpModal',
  components: { GlModal },
  props: { value: { type: Boolean, default: false } },
  data: () => ({
    session,
    shortcuts: [
      { key: '/', text: 'Focus the search bar' },
      { key: '?', text: 'Show this help' },
      { key: 'p', text: 'Switch project (project and group pages)' },
      { key: 't', text: 'Find a file (repository pages)' },
      { key: 'f', text: 'Filter the file tree (repository pages)' },
      { key: 'Esc', text: 'Close menus and dialogs' },
      { key: 'Esc Tab', text: 'Leave the code editor (Esc, then Tab); its ? button lists what it can do' },
    ],
  }),
};
</script>

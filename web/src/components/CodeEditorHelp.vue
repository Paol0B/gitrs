<template>
  <gl-modal :visible="value" :modal-id="`code-editor-help-${_uid}`" title="Code editor" scrollable :action-cancel="{ text: 'Close' }" @change="$emit('input', $event)">
    <p class="gl-text-subtle">
      The file name picks the syntax highlighting. Brackets and quotes close themselves, the matching bracket is
      marked, and a new line keeps the indentation.
    </p>
    <table class="gl-w-full">
      <tbody v-for="g in groups" :key="g.title">
        <tr>
          <th colspan="2" scope="rowgroup" class="gl-pb-2 gl-pt-4 gl-text-left">{{ g.title }}</th>
        </tr>
        <tr v-for="[keys, text] in g.rows" :key="text">
          <td class="gl-whitespace-nowrap gl-py-2 gl-pr-5">
            <kbd v-for="k in keys" :key="k" class="gl-mr-2">{{ k }}</kbd>
          </td>
          <td class="gl-py-2">{{ text }}</td>
        </tr>
      </tbody>
    </table>
  </gl-modal>
</template>

<script>
import { GlModal } from '@gitlab/ui';

// The same test CodeMirror uses to pick the Mac variant of a key binding.
const mac = /Mac|iP(hone|[oa]d)/.test(navigator.platform);
const mod = mac ? '⌘' : 'Ctrl';

// What the code editor can do. The keys are the bindings set up in ../codemirror.js.
export default {
  name: 'CodeEditorHelp',
  components: { GlModal },
  props: { value: { type: Boolean, default: false } },
  data: () => ({
    groups: [
      {
        title: 'Selection and cursors',
        rows: [
          [['Alt+drag'], 'Select a column (rectangular selection)'],
          [[`${mod}+click`], 'Add a cursor'],
          [[`${mod}+Alt+↑`, `${mod}+Alt+↓`], 'Add a cursor on the line above or below'],
          [[`${mod}+D`], 'Select the next occurrence of the selection'],
          [[`${mod}+Shift+L`], 'Select every occurrence of the selection'],
          [[mac ? 'Ctrl+L' : 'Alt+L'], 'Select the line'],
          [[`${mod}+I`], 'Grow the selection to the enclosing block'],
          [['Esc'], 'Go back to one cursor'],
        ],
      },
      {
        title: 'Search',
        rows: [
          [[`${mod}+F`], 'Search and replace, with match case, regexp and whole word'],
          [['F3', `${mod}+G`], 'Next match (with Shift: the previous one)'],
          [[`${mod}+Alt+G`], 'Go to a line'],
        ],
      },
      {
        title: 'Editing',
        rows: [
          [['Tab', 'Shift+Tab'], 'Indent or outdent'],
          [[`${mod}+/`], 'Comment or uncomment the lines'],
          [[mac ? 'Ctrl+Shift+A' : 'Shift+Alt+A'], 'Comment or uncomment as a block'],
          [['Alt+↑', 'Alt+↓'], 'Move the line up or down'],
          [['Shift+Alt+↑', 'Shift+Alt+↓'], 'Copy the line up or down'],
          [[`${mod}+Shift+K`], 'Delete the line'],
          [[`${mod}+Enter`], 'Add an empty line below'],
          [[`${mod}+Shift+\\`], 'Jump to the matching bracket'],
          [[`${mod}+Z`], 'Undo'],
          [[mac ? '⌘+Shift+Z' : 'Ctrl+Y'], 'Redo'],
        ],
      },
      {
        title: 'Folding',
        rows: [
          [mac ? ['⌘+Alt+[', '⌘+Alt+]'] : ['Ctrl+Shift+[', 'Ctrl+Shift+]'], 'Fold or unfold the block (or click the arrow next to its line number)'],
          [['Ctrl+Alt+[', 'Ctrl+Alt+]'], 'Fold or unfold everything'],
        ],
      },
      {
        title: 'Keyboard',
        rows: [
          [['Esc', 'Tab'], 'Leave the editor: press Esc, then Tab'],
          [['F1'], 'Show this help'],
        ],
      },
    ],
  }),
};
</script>

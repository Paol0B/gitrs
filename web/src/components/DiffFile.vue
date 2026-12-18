<template>
  <div :id="anchor" class="gl-mb-4 gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
    <div class="gl-sticky gl-top-0 gl-z-1 gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-rounded-t-base gl-border-b-1 gl-border-b-solid gl-border-default gl-bg-subtle gl-px-3 gl-py-2">
      <gl-button
        :icon="open ? 'chevron-down' : 'chevron-right'"
        size="small"
        category="tertiary"
        :aria-label="open ? 'Collapse file' : 'Expand file'"
        @click="open = !open"
      />
      <file-icon :name="file.new_path || file.old_path" />
      <span class="gl-min-w-0 gl-break-all gl-font-monospace gl-text-sm gl-font-bold">
        <template v-if="file.renamed_file">{{ file.old_path }} → </template>{{ file.new_path }}
      </span>
      <gl-badge v-if="file.new_file" variant="success">new</gl-badge>
      <gl-badge v-if="file.deleted_file" variant="danger">deleted</gl-badge>
      <gl-badge v-if="file.renamed_file" variant="info">renamed</gl-badge>
      <span v-if="file.a_mode && file.b_mode && file.a_mode !== file.b_mode && !file.new_file && !file.deleted_file" class="gl-text-sm gl-text-subtle">
        mode {{ file.a_mode }} → {{ file.b_mode }}
      </span>
      <div class="gl-grow"></div>
      <span class="gl-text-sm"><span class="gl-text-success">+{{ added }}</span> <span class="gl-text-danger">−{{ removed }}</span></span>
      <gl-form-checkbox v-if="viewed !== null" :checked="viewed" class="gl-mb-0 gl-text-sm" @change="$emit('viewed', $event)">Viewed</gl-form-checkbox>
      <gl-button v-if="viewUrl" :to="viewUrl" size="small">View file</gl-button>
    </div>
    <template v-if="open">
      <div v-if="file.too_large" class="gl-p-4 gl-text-center gl-text-subtle">This diff is too large to display.</div>
      <div v-else-if="file.collapsed" class="gl-p-4 gl-text-center gl-text-subtle">This diff is collapsed because it exceeds the size limits.</div>
      <div v-else-if="!rows.length" class="gl-p-4 gl-text-center gl-text-subtle">No displayable changes (binary file or mode change).</div>
      <div v-else class="gl-overflow-x-auto">
        <table class="diff-table hljs">
          <tbody>
            <template v-for="(row, i) in rows">
              <tr :key="`r${i}`" :class="`diff-${row.type}`">
                <template v-if="row.type === 'hunk' || row.type === 'meta'">
                  <td class="diff-num"></td>
                  <td class="diff-num"></td>
                  <td class="diff-code">{{ row.text }}</td>
                </template>
                <template v-else>
                  <td class="diff-num">
                    <button v-if="canComment" type="button" class="diff-comment-btn" title="Add a comment to this line" aria-label="Add a comment to this line" @click="openForm(i)">
                      <gl-icon name="comment" :size="12" />
                    </button>
                    <span>{{ row.oldLine }}</span>
                  </td>
                  <td class="diff-num"><span>{{ row.newLine }}</span></td>
                  <td class="diff-code"><span class="diff-sign">{{ sign(row) }}</span><template v-if="hl && hl[i]"><span v-for="(seg, j) in hl[i]" :key="j" :class="seg.c">{{ seg.t }}</span></template><template v-else>{{ row.text }}</template></td>
                </template>
              </tr>
              <tr v-if="(byRow[i] && byRow[i].length) || formAt === i" :key="`d${i}`" class="diff-discussions">
                <td colspan="3" class="gl-p-3">
                  <div v-for="d in byRow[i] || []" :key="d.id">
                    <slot name="discussion" :discussion="d"></slot>
                  </div>
                  <div v-if="formAt === i" class="gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-bg-default gl-p-3">
                    <markdown-editor
                      ref="editor"
                      v-model="draft"
                      :project="project"
                      :rows="4"
                      :suggestion="suggestions && row.type !== 'old' ? row.text : null"
                      @submit="submit(row, reviewing)"
                    />
                    <div class="gl-mt-2 gl-flex gl-flex-wrap gl-gap-2">
                      <template v-if="submitDraft">
                        <gl-button variant="confirm" size="small" :loading="busy" :disabled="!draft.trim()" @click="submit(row, true)">
                          {{ reviewing ? 'Add to review' : 'Start a review' }}
                        </gl-button>
                        <gl-button size="small" :loading="busy" :disabled="!draft.trim()" @click="submit(row, false)">Add comment now</gl-button>
                      </template>
                      <gl-button v-else variant="confirm" size="small" :loading="busy" :disabled="!draft.trim()" @click="submit(row, false)">
                        Add comment
                      </gl-button>
                      <gl-button size="small" @click="formAt = null">Cancel</gl-button>
                    </div>
                    <p v-if="error" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
                  </div>
                </td>
              </tr>
            </template>
          </tbody>
        </table>
      </div>
    </template>
  </div>
</template>

<script>
import { GlBadge, GlButton, GlFormCheckbox, GlIcon } from '@gitlab/ui';
import FileIcon from './FileIcon.vue';
import { parseDiff, rowLines, rowMatches } from '../diff';
import { highlightLines } from '../highlight';
import MarkdownEditor from './MarkdownEditor.vue';

// One file of a diff (GitLab diff object). Line comments call `submitComment(lines, body)`
// where lines = {old_line, new_line}, or `submitDraft` (same arguments) for "Start a review";
// matching discussions render through the "discussion" slot. With `viewed` (not null) the header has
// a "Viewed" checkbox (emits "viewed") and a viewed file starts collapsed.
export default {
  name: 'DiffFile',
  components: { FileIcon, GlBadge, GlButton, GlFormCheckbox, GlIcon, MarkdownEditor },
  props: {
    file: { type: Object, required: true },
    project: { type: Object, required: true },
    viewUrl: { type: String, default: null },
    discussions: { type: Array, default: () => [] },
    canComment: { type: Boolean, default: false },
    submitComment: { type: Function, default: null },
    submitDraft: { type: Function, default: null },
    reviewing: { type: Boolean, default: false }, // the user has draft comments: "Add to review"
    suggestions: { type: Boolean, default: false }, // "Insert suggestion" in new-side line comments
    viewed: { type: Boolean, default: null },
  },
  data() {
    return { open: !this.viewed && (!this.file.collapsed || this.file.too_large), formAt: null, draft: '', busy: false, error: '', hl: null };
  },
  computed: {
    rows() {
      return Object.freeze(parseDiff(this.file.diff));
    },
    added() {
      return this.rows.filter((r) => r.type === 'new').length;
    },
    removed() {
      return this.rows.filter((r) => r.type === 'old').length;
    },
    anchor() {
      return `diff-${this.file.new_path}`;
    },
    byRow() {
      const out = {};
      this.discussions.forEach((d) => {
        const pos = d.notes[0] && d.notes[0].position;
        if (!pos || (pos.new_path !== this.file.new_path && pos.old_path !== this.file.old_path)) return;
        const i = this.rows.findIndex((r) => r.type !== 'hunk' && r.type !== 'meta' && rowMatches(r, pos));
        if (i >= 0) (out[i] = out[i] || []).push(d);
      });
      return out;
    },
  },
  watch: {
    file: { handler: 'highlight', immediate: true },
    viewed(v) {
      this.open = !v;
    },
  },
  methods: {
    // Highlights the code rows of this file as one text (best effort across hunks).
    async highlight() {
      this.hl = null;
      const idx = [];
      const text = [];
      this.rows.forEach((r, i) => {
        if (r.type !== 'hunk' && r.type !== 'meta') {
          idx.push(i);
          text.push(r.text);
        }
      });
      if (!idx.length) return;
      const lines = await highlightLines(text.join('\n'), this.file.new_path || this.file.old_path);
      if (!lines) return;
      const hl = {};
      idx.forEach((rowIndex, k) => {
        hl[rowIndex] = lines[k] || [];
      });
      this.hl = Object.freeze(hl);
    },
    sign(row) {
      return { new: '+', old: '-' }[row.type] || ' ';
    },
    openForm(i) {
      this.formAt = i;
      this.draft = '';
      this.error = '';
      this.$nextTick(() => {
        const ed = this.$refs.editor;
        (Array.isArray(ed) ? ed[0] : ed)?.focus();
      });
    },
    async submit(row, asDraft) {
      if (this.busy || !this.draft.trim()) return;
      this.busy = true;
      this.error = '';
      try {
        await (asDraft && this.submitDraft ? this.submitDraft : this.submitComment)(rowLines(row), this.draft);
        this.formAt = null;
        this.draft = '';
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
  },
};
</script>

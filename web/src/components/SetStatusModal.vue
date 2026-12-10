<template>
  <gl-modal
    :visible="visible"
    modal-id="set-user-status"
    title="Set status"
    :action-primary="{ text: 'Set status', attributes: { variant: 'confirm', loading: saving, disabled: loading || tooLong } }"
    :action-secondary="isSet ? { text: 'Remove status', attributes: { variant: 'danger', category: 'secondary', disabled: saving } } : null"
    :action-cancel="{ text: 'Cancel' }"
    @change="$emit('change', $event)"
    @shown="open"
    @primary.prevent="save"
    @secondary.prevent="remove"
  >
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <template v-else>
      <div class="gl-flex gl-gap-2">
        <gl-collapsible-listbox
          :items="items"
          :selected="form.emoji || null"
          :icon="glyph ? '' : 'slight-smile'"
          :toggle-text="glyph || 'Add status emoji'"
          :text-sr-only="!glyph"
          :reset-button-label="form.emoji ? 'Remove emoji' : ''"
          header-text="Status emoji"
          no-results-text="No matching emoji"
          searchable
          @search="term = $event"
          @select="form.emoji = $event"
          @reset="form.emoji = ''"
        >
          <template #list-item="{ item }">
            <span class="gl-flex gl-items-center gl-gap-2"><span>{{ item.emoji }}</span>{{ item.text }}</span>
          </template>
        </gl-collapsible-listbox>
        <gl-form-input v-model="form.message" placeholder="What's your status?" aria-label="Status message" class="gl-grow" @keydown.enter.prevent="save" />
      </div>
      <p class="gl-mb-4 gl-mt-1 gl-text-sm" :class="tooLong ? 'gl-text-danger' : 'gl-text-subtle'" aria-live="polite">{{ remaining }} characters remaining</p>
      <gl-form-checkbox v-model="form.busy">
        Set yourself as busy
        <template #help>Shown as "(Busy)" when someone picks you as assignee or reviewer.</template>
      </gl-form-checkbox>
      <gl-form-group label="Clear status after" label-for="status-clear" :description="clearHint" class="gl-mb-0 gl-mt-4">
        <gl-form-select id="status-clear" v-model="form.clearAfter" :options="clearOptions" class="gl-w-auto" />
      </gl-form-group>
      <p v-if="error" class="gl-mb-0 gl-mt-3 gl-text-danger">{{ error }}</p>
    </template>
  </gl-modal>
</template>

<script>
import { GlCollapsibleListbox, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormSelect, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api, request } from '../api';
import { searchEmojis } from '../editor';
import { emojis } from '../emojis';
import { CLEAR_STATUS_AFTER, clearsAt, STATUS_MAX, statusLength, statusRequest } from '../identity';
import { FREQUENT_EMOJIS } from '../issuable';
import { session } from '../session';
import { setStatus } from '../userStatus';
import { formatDate } from '../utils';

// The "Set status" dialog of the user menu (v-model: visibility).
export default {
  name: 'SetStatusModal',
  components: { GlCollapsibleListbox, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormSelect, GlLoadingIcon, GlModal },
  model: { prop: 'visible', event: 'change' },
  props: { visible: { type: Boolean, default: false } },
  data: () => ({
    current: null, list: null, term: '', loading: true, saving: false, error: '',
    form: { emoji: '', message: '', busy: false, clearAfter: '' },
  }),
  computed: {
    isSet() {
      const c = this.current;
      return Boolean(c && (c.emoji || c.message || c.availability === 'busy'));
    },
    items() {
      const found = this.term && this.list ? searchEmojis(this.list, this.term, 30) : FREQUENT_EMOJIS;
      return found.map((e) => ({ value: e.name, text: `:${e.name}:`, emoji: e.emoji }));
    },
    glyph() {
      const n = this.form.emoji;
      const e = n && [...FREQUENT_EMOJIS, ...(this.list || [])].find((x) => x.name === n || (x.aliases || []).includes(n));
      return e ? e.emoji : n ? `:${n}:` : '';
    },
    remaining() {
      return STATUS_MAX - statusLength(this.form.message);
    },
    tooLong() {
      return this.remaining < 0;
    },
    clearOptions() {
      const presets = CLEAR_STATUS_AFTER.map((p) => ({ value: p.value, text: p.text }));
      const at = this.current && this.current.clear_status_at;
      return at ? [{ value: 'keep', text: `Unchanged (resets ${formatDate(at)})` }, ...presets] : presets;
    },
    clearHint() {
      const at = clearsAt(this.form.clearAfter);
      return at ? `Your status resets ${formatDate(at)}.` : '';
    },
  },
  methods: {
    async open() {
      this.loading = true;
      this.error = '';
      this.term = '';
      try {
        const [s, list] = await Promise.all([api.get('/user/status'), emojis().catch(() => null)]);
        this.current = s;
        this.list = list;
        this.form = { emoji: s.emoji || '', message: s.message || '', busy: s.availability === 'busy', clearAfter: s.clear_status_at ? 'keep' : '' };
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async submit(method, body) {
      if (this.saving) return;
      this.saving = true;
      this.error = '';
      try {
        setStatus(session.user.id, await request(method, '/user/status', { body }));
        this.$emit('change', false);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    save() {
      if (this.loading || this.tooLong) return;
      const { method, body } = statusRequest(this.form);
      this.submit(method, body);
    },
    remove() {
      this.submit('PUT', {});
    },
  },
};
</script>

<template>
  <div>
    <div class="gl-mb-2 gl-flex gl-items-center gl-gap-3">
      <h1 class="gl-m-0 gl-grow gl-text-size-h1">Webhooks</h1>
      <gl-button variant="confirm" @click="openForm(null)">Add new webhook</gl-button>
    </div>
    <p class="gl-text-subtle">Webhooks send a POST request with a GitLab-format JSON payload to a URL when events happen in this project.</p>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="notice" variant="success" class="gl-mb-4" @dismiss="notice = ''">{{ notice }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <p v-else-if="!hooks.length" class="gl-text-subtle">No webhooks enabled.</p>
    <div v-for="h in hooks" :key="h.id" class="gl-mb-4 gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
      <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-px-4 gl-py-3">
        <div class="gl-min-w-0 gl-grow">
          <div class="gl-break-all gl-font-bold">{{ h.name || h.url }}</div>
          <div v-if="h.name" class="gl-break-all gl-text-sm gl-text-subtle">{{ h.url }}</div>
          <div class="gl-mt-1 gl-flex gl-flex-wrap gl-gap-1">
            <gl-badge v-for="e in EVENTS.filter((x) => h[x.key])" :key="e.key" variant="neutral">{{ e.text }}</gl-badge>
            <gl-badge :variant="h.enable_ssl_verification ? 'success' : 'warning'">SSL verification {{ h.enable_ssl_verification ? 'enabled' : 'disabled' }}</gl-badge>
          </div>
        </div>
        <gl-disclosure-dropdown :items="testItems(h)" toggle-text="Test" size="small" />
        <gl-button size="small" @click="toggleDeliveries(h)">{{ open === h.id ? 'Hide deliveries' : 'Recent deliveries' }}</gl-button>
        <gl-button size="small" icon="pencil" aria-label="Edit webhook" title="Edit" @click="openForm(h)" />
        <gl-button size="small" icon="remove" variant="danger" category="secondary" aria-label="Delete webhook" title="Delete" @click="remove(h)" />
      </div>
      <div v-if="open === h.id" class="gl-border-t-1 gl-border-t-solid gl-border-default gl-p-4">
        <gl-loading-icon v-if="deliveriesLoading" size="sm" />
        <gl-table v-else :items="deliveries" :fields="deliveryFields" show-empty empty-text="No deliveries yet." small hover @row-clicked="showDelivery">
          <template #cell(status)="{ item }">
            <gl-badge :variant="item.response_status >= 200 && item.response_status < 300 ? 'success' : 'danger'">
              {{ item.response_status || 'error' }}
            </gl-badge>
          </template>
          <template #cell(duration)="{ item }">{{ item.duration_ms !== null ? `${item.duration_ms} ms` : '' }}</template>
          <template #cell(created)="{ item }"><time-ago :date="item.created_at" /></template>
        </gl-table>
        <pager-local :page="deliveriesPage" :has-next="deliveriesNext" @input="loadDeliveries(h, $event)" />
      </div>
    </div>

    <gl-modal v-model="showForm" modal-id="hook-form" size="lg" :title="editing ? 'Edit webhook' : 'Add webhook'" :action-primary="{ text: editing ? 'Save changes' : 'Add webhook', attributes: { variant: 'confirm', loading: saving } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="save">
      <gl-form-group label="URL" label-for="hook-url">
        <gl-form-input id="hook-url" v-model="form.url" type="url" placeholder="https://example.com/hook" />
      </gl-form-group>
      <gl-form-group label="Name (optional)" label-for="hook-name">
        <gl-form-input id="hook-name" v-model="form.name" />
      </gl-form-group>
      <gl-form-group label="Secret token" label-for="hook-token" :description="editing ? 'Leave empty to keep the current token.' : 'Sent in the X-Gitlab-Token header.'">
        <gl-form-input id="hook-token" v-model="form.token" type="password" autocomplete="new-password" />
      </gl-form-group>
      <gl-form-group label="Trigger">
        <gl-form-checkbox v-for="e in EVENTS" :key="e.key" v-model="form[e.key]">{{ e.text }}</gl-form-checkbox>
      </gl-form-group>
      <gl-form-group v-if="form.push_events" label="Push events branch filter (optional)" label-for="hook-filter" description="Wildcard pattern, e.g. main or release/*">
        <gl-form-input id="hook-filter" v-model="form.push_events_branch_filter" />
      </gl-form-group>
      <gl-form-checkbox v-model="form.enable_ssl_verification">Enable SSL verification</gl-form-checkbox>
      <p v-if="formError" class="gl-mt-3 gl-text-danger">{{ formError }}</p>
    </gl-modal>

    <gl-modal v-model="showDeliveryModal" modal-id="delivery" size="lg" title="Webhook delivery" :action-cancel="{ text: 'Close' }">
      <template v-if="delivery">
        <p>
          <strong>{{ delivery.event }}</strong> to <code class="gl-break-all">{{ delivery.url }}</code> ·
          status {{ delivery.response_status || 'none' }} · {{ delivery.duration_ms }} ms · {{ formatDate(delivery.created_at) }}
        </p>
        <gl-alert v-if="delivery.error" variant="danger" :dismissible="false" class="gl-mb-3">{{ delivery.error }}</gl-alert>
        <h3 class="gl-heading-4">Request body</h3>
        <pre class="gl-max-h-31 gl-overflow-auto">{{ pretty(delivery.request_body) }}</pre>
        <h3 class="gl-heading-4">Response body</h3>
        <pre class="gl-max-h-31 gl-overflow-auto">{{ delivery.response_body }}</pre>
      </template>
    </gl-modal>
  </div>
</template>

<script>
import {
  GlAlert, GlBadge, GlButton, GlDisclosureDropdown, GlFormCheckbox, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal, GlPagination, GlTable,
} from '@gitlab/ui';
import { api } from '../../../api';
import { confirmAction } from '../../../confirm';
import TimeAgo from '../../../components/TimeAgo.vue';
import { formatDate, projectApi } from '../../../utils';

const EVENTS = [
  { key: 'push_events', text: 'Push events' },
  { key: 'tag_push_events', text: 'Tag push events' },
  { key: 'issues_events', text: 'Issues events' },
  { key: 'merge_requests_events', text: 'Merge request events' },
  { key: 'note_events', text: 'Comments' },
  { key: 'pipeline_events', text: 'Pipeline events' },
  { key: 'job_events', text: 'Job events' },
  { key: 'releases_events', text: 'Releases events' },
  { key: 'deployment_events', text: 'Deployment events' },
  { key: 'wiki_page_events', text: 'Wiki page events' },
];
const PER_PAGE = 20;

// Compact prev/next pager for the internal deliveries endpoint (component-local page state).
const PagerLocal = {
  name: 'PagerLocal',
  components: { GlPagination },
  props: { page: { type: Number, required: true }, hasNext: { type: Boolean, default: false } },
  render(h) {
    if (this.page === 1 && !this.hasNext) return h();
    return h(GlPagination, {
      props: { value: this.page, perPage: PER_PAGE, prevPage: this.page > 1 ? this.page - 1 : null, nextPage: this.hasNext ? this.page + 1 : null, align: 'center' },
      on: { input: (p) => this.$emit('input', p) },
      class: 'gl-mt-3',
    });
  },
};

export default {
  name: 'ProjectHooks',
  components: {
    GlAlert, GlBadge, GlButton, GlDisclosureDropdown, GlFormCheckbox, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal, GlTable, PagerLocal, TimeAgo,
  },
  props: { project: { type: Object, required: true } },
  data: () => ({
    EVENTS, hooks: [], loading: true, error: '', notice: '',
    showForm: false, editing: null, form: {}, saving: false, formError: '',
    open: null, deliveries: [], deliveriesLoading: false, deliveriesPage: 1, deliveriesNext: false,
    delivery: null, showDeliveryModal: false,
    deliveryFields: [
      { key: 'status', label: 'Status' },
      { key: 'event', label: 'Trigger' },
      { key: 'duration', label: 'Elapsed time' },
      { key: 'created', label: 'Request time' },
    ],
  }),
  created() {
    this.load();
  },
  methods: {
    formatDate,
    pretty(body) {
      try {
        return JSON.stringify(JSON.parse(body), null, 2);
      } catch {
        return body;
      }
    },
    testItems(h) {
      return EVENTS.map((e) => ({ text: e.text, action: () => this.test(h, e.key) }));
    },
    async load() {
      this.loading = true;
      try {
        this.hooks = await api.all(projectApi(this.project, '/hooks'));
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    openForm(h) {
      this.editing = h;
      const base = { url: '', name: '', token: '', push_events_branch_filter: '', enable_ssl_verification: true };
      EVENTS.forEach((e) => {
        base[e.key] = e.key === 'push_events';
      });
      this.form = h ? { ...base, ...Object.fromEntries(Object.keys(base).map((k) => [k, h[k] ?? base[k]])), token: '' } : base;
      this.formError = '';
      this.showForm = true;
    },
    async save() {
      this.saving = true;
      this.formError = '';
      const body = { ...this.form };
      if (!body.token) delete body.token;
      try {
        if (this.editing) await api.put(projectApi(this.project, `/hooks/${this.editing.id}`), body);
        else await api.post(projectApi(this.project, '/hooks'), body);
        this.showForm = false;
        await this.load();
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove(h) {
      if (!(await confirmAction({ title: 'Delete webhook', body: `Delete the webhook for ${h.url}?`, ok: 'Delete webhook' }))) return;
      try {
        await api.del(projectApi(this.project, `/hooks/${h.id}`));
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async test(h, trigger) {
      this.error = '';
      this.notice = '';
      try {
        const r = await api.post(`/-/project/${this.project.id}/hooks/${h.id}/test`, undefined, { trigger });
        this.notice = (r && r.message) || 'Test event sent.';
        if (this.open === h.id) this.loadDeliveries(h, 1);
      } catch (e) {
        this.error = e.message;
      }
    },
    toggleDeliveries(h) {
      if (this.open === h.id) {
        this.open = null;
        return;
      }
      this.open = h.id;
      this.loadDeliveries(h, 1);
    },
    async loadDeliveries(h, page) {
      this.deliveriesLoading = true;
      try {
        const r = await api.page(`/-/project/${this.project.id}/hooks/${h.id}/deliveries`, { page, per_page: PER_PAGE });
        this.deliveries = r.items;
        this.deliveriesPage = page;
        this.deliveriesNext = r.nextPage ? true : r.total === null && r.items.length === PER_PAGE;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.deliveriesLoading = false;
      }
    },
    showDelivery(item) {
      this.delivery = item;
      this.showDeliveryModal = true;
    },
  },
};
</script>

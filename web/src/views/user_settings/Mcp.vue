<template>
  <div class="page">
    <h1 class="gl-mt-0 gl-text-size-h1">MCP</h1>
    <p class="gl-text-subtle">
      MCP tokens let an AI assistant use gitrs through the Model Context Protocol, within the limits you set here. Every call is logged below.
    </p>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="created" variant="success" class="gl-mb-4" title="Your new MCP token" @dismiss="created = null">
      <p>Copy it now: you won't be able to see it again.</p>
      <gl-form-input-group :value="created" readonly select-on-click class="gl-max-w-48">
        <template #append><gl-clipboard-button :text="created" title="Copy token" /></template>
      </gl-form-input-group>
    </gl-alert>

    <settings-block title="Connection" description="Where an MCP client connects, and how it sends the token." expanded>
      <gl-form-group label="Server URL" label-for="mcp-url" description="Streamable HTTP transport. Send the token in the Authorization header: Authorization: Bearer <token>">
        <gl-form-input-group id="mcp-url" :value="endpoint" readonly select-on-click class="gl-max-w-48">
          <template #append><gl-clipboard-button :text="endpoint" title="Copy URL" /></template>
        </gl-form-input-group>
      </gl-form-group>
    </settings-block>

    <settings-block title="Tokens" description="One token per assistant: each has its own level, toolsets, projects and expiration." expanded>
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <gl-table v-else :items="tokens" :fields="tokenFields" show-empty empty-text="No MCP tokens yet." stacked="md">
        <template #cell(level)="{ item }"><gl-badge :variant="badge(item.level)">{{ item.level }}</gl-badge></template>
        <template #cell(toolsets)="{ item }">{{ item.toolsets.join(', ') || '—' }}</template>
        <template #cell(projects)="{ item }">{{ item.all_projects ? 'All' : item.projects.map((p) => p.path || `#${p.id}`).join(', ') }}</template>
        <template #cell(branch_patterns)="{ item }"><code v-if="item.level !== 'read'">{{ item.branch_patterns.join(' ') || '—' }}</code><span v-else>—</span></template>
        <template #cell(state)="{ item }"><gl-badge :variant="stateBadge(item.state)">{{ item.state }}</gl-badge></template>
        <template #cell(last_used_at)="{ item }">
          <template v-if="item.last_used_at"><time-ago :date="item.last_used_at" /><div v-if="item.last_client" class="gl-text-sm gl-text-subtle">{{ item.last_client }}</div></template>
          <span v-else>Never</span>
        </template>
        <template #cell(calls)="{ item }">
          {{ item.calls_24h }}
          <div v-if="item.throttled_count" class="gl-text-sm gl-text-warning">{{ item.throttled_count }} over limit<span v-if="item.throttled_at">, last <time-ago :date="item.throttled_at" /></span></div>
        </template>
        <template #cell(actions)="{ item }">
          <div v-if="!item.revoked" class="gl-flex gl-flex-wrap gl-justify-end gl-gap-2">
            <gl-button size="small" @click="setPaused(item, !item.paused)">{{ item.paused ? 'Resume' : 'Pause' }}</gl-button>
            <gl-button size="small" @click="edit(item)">Edit</gl-button>
            <gl-button size="small" variant="danger" category="secondary" @click="revoke(item)">Revoke</gl-button>
          </div>
        </template>
      </gl-table>
      <div v-if="!showForm && !editing" class="gl-mt-4 gl-flex gl-flex-wrap gl-gap-3">
        <gl-button icon="plus" @click="showForm = true">Add a token</gl-button>
        <gl-button v-if="tokens.some((t) => t.state === 'active')" variant="danger" category="secondary" @click="pauseAll">Pause all</gl-button>
      </div>
      <gl-form v-else ref="form" class="settings-add gl-max-w-limited" @submit.prevent="save">
        <h3 class="gl-mt-0 gl-text-base">{{ editing ? `Edit “${editing.name}”` : 'Add an MCP token' }}</h3>
        <gl-form-group label="Token name" label-for="mcp-name">
          <gl-form-input id="mcp-name" v-model="form.name" required maxlength="255" />
        </gl-form-group>
        <gl-form-group label="Level">
          <gl-form-radio-group v-model="form.level" :options="levels" stacked />
        </gl-form-group>
        <gl-form-group label="Toolsets" description="whoami, list_projects and get_project are always available.">
          <gl-form-checkbox v-for="s in toolsets" :key="s.value" v-model="form.toolsets" :value="s.value">
            {{ s.value }}
            <template #help>{{ s.help }}</template>
          </gl-form-checkbox>
        </gl-form-group>
        <gl-form-group label="Projects">
          <gl-form-radio-group v-model="form.scope" :options="scopes" />
          <div v-if="form.scope === 'some'" class="gl-mt-3 gl-max-h-31 gl-overflow-y-auto gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-p-3">
            <gl-loading-icon v-if="!projects" size="sm" />
            <p v-else-if="!projects.length" class="gl-mb-0 gl-text-subtle">You cannot see any project.</p>
            <gl-form-checkbox v-for="p in projects || []" :key="p.id" v-model="form.projects" :value="p.id">
              {{ p.path_with_namespace }} <gl-badge class="gl-ml-2" variant="neutral">{{ p.visibility }}</gl-badge>
            </gl-form-checkbox>
          </div>
        </gl-form-group>
        <gl-form-group
          v-if="form.level !== 'read'"
          label="Branch patterns"
          label-for="mcp-patterns"
          description="One per line, same syntax as protected branches (* also matches /). Tools that create, commit to, delete or merge into a branch only work on these."
        >
          <gl-form-textarea id="mcp-patterns" v-model="form.patterns" rows="3" class="gl-font-monospace" />
        </gl-form-group>
        <gl-form-group label="Expiration date" label-for="mcp-exp" :description="`Required, at most ${MAX_DAYS} days from today.`">
          <gl-form-input id="mcp-exp" v-model="form.expires_at" type="date" :min="day(1)" :max="day(MAX_DAYS)" required class="gl-w-20" />
        </gl-form-group>
        <gl-alert v-if="mixedVisibility" variant="warning" :dismissible="false" class="gl-mb-4">
          This token can write and reaches both private and non-private projects: an assistant could copy private content into a project others can see.
        </gl-alert>
        <div class="gl-mb-5 gl-rounded-base gl-bg-subtle gl-p-4" data-testid="mcp-preview">
          <strong>The assistant will see {{ preview.length }} tools</strong>
          <div v-for="g in previewGroups" :key="g.level" class="gl-mt-3">
            <gl-badge :variant="badge(g.level)">{{ g.level }}</gl-badge>
            <span class="gl-text-subtle gl-ml-2">{{ g.tools.length }}</span>
            <div class="gl-mt-2 gl-font-monospace gl-text-sm">{{ g.tools.map((t) => t.name).join(', ') }}</div>
          </div>
        </div>
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!canSave">{{ editing ? 'Save changes' : 'Create token' }}</gl-button>
        <gl-button class="gl-ml-2" @click="resetForm">Cancel</gl-button>
      </gl-form>
    </settings-block>

    <settings-block title="Activity" description="Every call made with your tokens: tool, project, arguments and outcome.">
      <gl-toggle v-model="live" label="Live" label-position="left" class="gl-mb-4" />
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-gap-3">
        <gl-form-select v-model="filters.token_id" :options="[{ value: '', text: 'All tokens' }, ...tokens.map((t) => ({ value: t.id, text: t.name }))]" class="gl-w-auto" />
        <gl-form-select v-model="filters.level" :options="[{ value: '', text: 'All flags' }, 'read', 'write', 'destructive']" class="gl-w-auto" />
        <gl-form-select v-model="filters.tool" :options="[{ value: '', text: 'All tools' }, ...catalog.map((t) => t.name)]" class="gl-w-auto" />
        <gl-form-select v-model="filters.project_id" :options="[{ value: '', text: 'All projects' }, ...projectOptions]" class="gl-w-auto" />
        <gl-form-select v-model="filters.outcome" :options="[{ value: '', text: 'All outcomes' }, 'ok', 'error', 'denied']" class="gl-w-auto" />
        <gl-form-input v-model="filters.from" type="date" class="gl-w-20" aria-label="From" />
        <gl-form-input v-model="filters.to" type="date" class="gl-w-20" aria-label="To" />
      </div>
      <gl-table :items="calls" :fields="callFields" show-empty empty-text="No calls." stacked="md" hover class="gl-cursor-pointer" @row-clicked="toggle">
        <template #cell(created_at)="{ item }"><time-ago :date="item.created_at" /></template>
        <template #cell(tool)="{ item }"><gl-badge :variant="badge(item.level)" class="gl-mr-2">{{ item.level }}</gl-badge><code>{{ item.tool }}</code></template>
        <template #cell(project_path)="{ item }">{{ item.project_path || (item.project_id ? `#${item.project_id}` : '—') }}</template>
        <template #cell(args)="{ item }"><span class="gl-block gl-max-w-26 gl-truncate gl-font-monospace gl-text-sm">{{ JSON.stringify(item.args) }}</span></template>
        <template #cell(outcome)="{ item }">
          <gl-badge :variant="item.outcome === 'ok' ? 'success' : item.outcome === 'denied' ? 'warning' : 'danger'">{{ item.outcome }}</gl-badge>
          <span v-if="item.error_code" class="gl-ml-2 gl-text-sm gl-text-subtle">{{ item.error_code }}</span>
        </template>
        <template #cell(duration_ms)="{ item }">{{ item.duration_ms }} ms</template>
        <template #row-details="{ item }">
          <dl class="gl-mb-0 gl-grid gl-grid-cols-[max-content_1fr] gl-gap-x-5 gl-gap-y-2 gl-text-sm">
            <dt>Arguments</dt><dd><pre class="gl-mb-0 gl-whitespace-pre-wrap">{{ JSON.stringify(item.args, null, 2) }}</pre></dd>
            <template v-if="item.result && item.result.error"><dt>Error</dt><dd>{{ item.result.error.message }}</dd></template>
            <template v-else-if="item.result"><dt>Result</dt><dd>
              <a v-if="item.result.web_url" :href="item.result.web_url">{{ item.result.web_url }}</a>
              <pre class="gl-mb-0 gl-whitespace-pre-wrap">{{ JSON.stringify(item.result, null, 2) }}</pre>
            </dd></template>
            <dt>Token</dt><dd>{{ item.token_name }}</dd>
            <dt>Client</dt><dd>{{ item.client || '—' }}</dd>
            <dt>IP</dt><dd>{{ item.ip || '—' }}</dd>
            <dt>Response</dt><dd>{{ item.response_bytes }} bytes</dd>
          </dl>
        </template>
      </gl-table>
      <gl-button v-if="older" class="gl-mt-3" :loading="loadingCalls" @click="loadCalls(true)">Load older</gl-button>
    </settings-block>
  </div>
</template>

<script>
import {
  GlAlert, GlBadge, GlButton, GlClipboardButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup,
  GlFormSelect, GlFormTextarea, GlLoadingIcon, GlTable, GlToggle,
} from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import { session } from '../../session';
import SettingsBlock from '../../components/SettingsBlock.vue';
import TimeAgo from '../../components/TimeAgo.vue';

const POLL = 3000;
const MAX_DAYS = 365;
const LEVELS = ['read', 'write', 'destructive'];
const day = (n) => new Date(Date.now() + n * 86400000).toISOString().slice(0, 10);
const blank = () => ({
  name: '', level: 'read', toolsets: ['repo', 'issues', 'mrs', 'ci'], scope: 'all', projects: [], patterns: 'llm/*', expires_at: day(90),
});

export default {
  name: 'McpSettings',
  components: {
    GlAlert, GlBadge, GlButton, GlClipboardButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup,
    GlFormSelect, GlFormTextarea, GlLoadingIcon, GlTable, GlToggle, SettingsBlock, TimeAgo,
  },
  data: () => ({
    MAX_DAYS,
    tokens: [], catalog: [], projects: null, loading: true, saving: false, created: null, error: '', editing: null, showForm: false, form: blank(),
    calls: [], older: null, loadingCalls: false, live: true, timer: null,
    filters: { token_id: '', level: '', tool: '', project_id: '', outcome: '', from: '', to: '' },
    levels: [
      { value: 'read', text: 'read — reads only, changes nothing' },
      { value: 'write', text: 'write — also creates and edits issues, MRs, comments, commits, branches, tags, releases, pipelines' },
      { value: 'destructive', text: 'destructive — also deletes, merges, and changes members and secrets' },
    ],
    toolsets: [
      { value: 'repo', help: 'Files, commits, diffs, code search, branches, tags, releases.' },
      { value: 'issues', help: 'Issues, comments, labels, milestones.' },
      { value: 'mrs', help: 'Merge requests, discussions, approvals, merge.' },
      { value: 'ci', help: 'Pipelines, jobs and their logs.' },
      { value: 'admin', help: 'Members, CI variables, protected branches, project description and default branch.' },
    ],
    scopes: [{ value: 'all', text: 'Every project you can see' }, { value: 'some', text: 'Only these projects' }],
    tokenFields: [
      { key: 'name', label: 'Name' },
      { key: 'level', label: 'Level' },
      { key: 'toolsets', label: 'Toolsets' },
      { key: 'projects', label: 'Projects' },
      { key: 'branch_patterns', label: 'Branches' },
      { key: 'state', label: 'State' },
      { key: 'expires_at', label: 'Expires', tdClass: 'gl-whitespace-nowrap' },
      { key: 'last_used_at', label: 'Last used' },
      { key: 'calls', label: 'Calls (24 h)' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
    callFields: [
      { key: 'created_at', label: 'Time', tdClass: 'gl-whitespace-nowrap' },
      { key: 'token_name', label: 'Token' },
      { key: 'tool', label: 'Tool', tdClass: 'gl-whitespace-nowrap' },
      { key: 'project_path', label: 'Project' },
      { key: 'args', label: 'Arguments' },
      { key: 'outcome', label: 'Outcome' },
      { key: 'duration_ms', label: 'Duration' },
      { key: 'response_bytes', label: 'Bytes' },
    ],
  }),
  computed: {
    endpoint() {
      return `${session.externalUrl}/mcp`;
    },
    // Same registry as tools/list: what the token in the form would be offered.
    preview() {
      const max = LEVELS.indexOf(this.form.level);
      return this.catalog.filter((t) => LEVELS.indexOf(t.level) <= max && (t.toolset === 'base' || this.form.toolsets.includes(t.toolset)));
    },
    previewGroups() {
      return LEVELS.map((level) => ({ level, tools: this.preview.filter((t) => t.level === level) })).filter((g) => g.tools.length);
    },
    perimeter() {
      const all = this.projects || [];
      return this.form.scope === 'all' ? all : all.filter((p) => this.form.projects.includes(p.id));
    },
    mixedVisibility() {
      const v = this.perimeter.map((p) => p.visibility);
      return this.form.level !== 'read' && v.includes('private') && v.some((x) => x !== 'private');
    },
    canSave() {
      return this.form.name.trim() && this.form.expires_at && (this.form.scope === 'all' || this.form.projects.length);
    },
    projectOptions() {
      return (this.projects || []).map((p) => ({ value: p.id, text: p.path_with_namespace }));
    },
  },
  watch: {
    filters: {
      deep: true,
      handler() {
        this.loadCalls();
      },
    },
    live(on) {
      if (on) this.poll();
      else clearTimeout(this.timer);
    },
  },
  created() {
    document.title = 'MCP · gitrs';
    this.load();
    this.loadCalls();
    api.get('/-/profile/mcp/tools').then((c) => (this.catalog = c), (e) => (this.error = e.message));
    // Everything the user can see is what "every project" grants (and what can be picked).
    api.all('/projects', { simple: true, order_by: 'path', sort: 'asc' }).then((p) => (this.projects = p), () => (this.projects = []));
    document.addEventListener('visibilitychange', this.onVisible);
  },
  beforeDestroy() {
    clearTimeout(this.timer);
    document.removeEventListener('visibilitychange', this.onVisible);
  },
  methods: {
    day,
    badge(level) {
      return { read: 'info', write: 'warning', destructive: 'danger' }[level] || 'neutral';
    },
    stateBadge(s) {
      return { active: 'success', paused: 'warning' }[s] || 'neutral';
    },
    async load() {
      this.loading = true;
      try {
        this.tokens = await api.get('/-/profile/mcp/tokens');
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    query(extra) {
      const q = { ...extra };
      for (const [k, v] of Object.entries(this.filters)) if (v !== '') q[k] = v;
      return q;
    },
    async loadCalls(more = false) {
      this.loadingCalls = true;
      try {
        const r = await api.get('/-/profile/mcp/calls', this.query(more ? { before: this.older } : {}));
        this.calls = more ? [...this.calls, ...r.items] : r.items;
        this.older = r.next_before;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loadingCalls = false;
      }
      if (!more) this.poll();
    },
    // Every 3 s while the page is visible: only rows newer than the newest shown.
    poll() {
      clearTimeout(this.timer);
      if (!this.live) return;
      this.timer = setTimeout(async () => {
        if (document.visibilityState === 'visible') {
          try {
            const after = this.calls.length ? this.calls[0].id : 0;
            const r = await api.get('/-/profile/mcp/calls', this.query({ after }));
            if (r.items.length) {
              this.calls = [...r.items, ...this.calls];
              this.load();
            }
          } catch {
            // keep polling; the next tick retries
          }
        }
        this.poll();
      }, POLL);
    },
    onVisible() {
      if (document.visibilityState === 'visible' && this.live) this.poll();
    },
    toggle(item) {
      this.$set(item, '_showDetails', !item._showDetails);
    },
    resetForm() {
      this.editing = null;
      this.showForm = false;
      this.form = blank();
    },
    edit(t) {
      this.editing = t;
      this.form = {
        name: t.name, level: t.level, toolsets: [...t.toolsets], scope: t.all_projects ? 'all' : 'some',
        projects: t.projects.map((p) => p.id), patterns: t.branch_patterns.join('\n'), expires_at: t.expires_at,
      };
      this.$nextTick(() => this.$refs.form.$el.scrollIntoView({ block: 'center' }));
    },
    body() {
      const f = this.form;
      return {
        name: f.name.trim(), level: f.level, toolsets: f.toolsets, all_projects: f.scope === 'all', projects: f.scope === 'all' ? [] : f.projects,
        branch_patterns: f.patterns.split('\n').map((s) => s.trim()).filter(Boolean), expires_at: f.expires_at,
      };
    },
    async save() {
      this.saving = true;
      this.error = '';
      try {
        if (this.editing) await api.put(`/-/profile/mcp/tokens/${this.editing.id}`, this.body());
        else this.created = (await api.post('/-/profile/mcp/tokens', this.body())).token;
        this.resetForm();
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    async setPaused(t, paused) {
      try {
        await api.put(`/-/profile/mcp/tokens/${t.id}`, { paused });
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async pauseAll() {
      try {
        await api.post('/-/profile/mcp/pause_all', {});
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async revoke(t) {
      if (!(await confirmAction({ title: 'Revoke token', body: `Revoke "${t.name}"? This cannot be undone: clients using it stop working immediately.`, ok: 'Revoke' }))) return;
      try {
        await api.del(`/-/profile/mcp/tokens/${t.id}`);
        if (this.editing && this.editing.id === t.id) this.resetForm();
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>

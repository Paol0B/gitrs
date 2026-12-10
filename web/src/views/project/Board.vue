<template>
  <div>
    <page-header title="Issue boards" description="Plan and track work: drag issues between lists to change their labels, assignee, milestone or state.">
      <template #actions>
        <gl-collapsible-listbox
          v-if="board"
          :items="boards.map((b) => ({ value: b.id, text: b.name }))"
          :selected="board.id"
          :toggle-text="board.name"
          header-text="Switch board"
          @select="open($event)"
        />
        <gl-button icon="retry" :aria-label="'Refresh board'" title="Refresh board" :loading="refreshing" @click="refresh" />
        <gl-disclosure-dropdown v-if="board && canEdit" :items="boardActions" icon="settings" toggle-text="Board settings" text-sr-only no-caret placement="bottom-end" />
      </template>
    </page-header>
    <filter-bar v-if="board" :value="filterTokens" :tokens="tokenConfigs" :storage-key="`board-${project.id}`" @filter="onFilter">
      <gl-collapsible-listbox
        v-if="canEdit"
        :items="addItems"
        toggle-text="Add list"
        header-text="New list"
        :searching="searching"
        searchable
        placement="bottom-end"
        no-results-text="Nothing left to add"
        @shown="loadAdd"
        @search="searchAdd"
        @select="addList"
      />
    </filter-bar>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!board" illustration="issues" title="There are no boards yet" description="A Reporter of this project can create the first board." />
    <div v-else class="board" @dragend="drag = null">
      <board-list
        v-for="col in columns"
        :key="col.id"
        :ref="`list-${col.id}`"
        :column="col"
        :columns="columns"
        :board="board"
        :project="project"
        :filters="filters"
        :labels="labels"
        :blocked="blocked"
        :can-edit="canEdit"
        :dragging="drag"
        @drag-start="drag = $event"
        @drag-end="drag = null"
        @drop="onDrop"
        @move="onMove"
        @created="onCreated"
        @list-action="onListAction"
        @error="error = $event"
      />
    </div>

    <gl-modal v-model="form.show" modal-id="board-form" :title="form.id ? 'Edit board' : 'Create new board'" :action-primary="{ text: form.id ? 'Save changes' : 'Create board', attributes: { variant: 'confirm', loading: form.saving, disabled: !form.name.trim() } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="saveBoard">
      <gl-form-group label="Title" label-for="board-name">
        <gl-form-input id="board-name" v-model="form.name" @keydown.enter.prevent="saveBoard" />
      </gl-form-group>
      <template v-if="form.id">
        <gl-form-checkbox v-model="form.open">Show the Open list</gl-form-checkbox>
        <gl-form-checkbox v-model="form.closed">Show the Closed list</gl-form-checkbox>
      </template>
      <p v-if="form.error" class="gl-text-danger">{{ form.error }}</p>
    </gl-modal>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlCollapsibleListbox, GlDisclosureDropdown, GlFormCheckbox, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api } from '../../api';
import { boardColumns, movePayload, reorderIds } from '../../board';
import BoardList from '../../components/BoardList.vue';
import EmptyState from '../../components/EmptyState.vue';
import FilterBar from '../../components/FilterBar.vue';
import PageHeader from '../../components/PageHeader.vue';
import { confirmAction } from '../../confirm';
import { FILTER_KEYS, filterQuery, queryToTokens, sameFilters, tokensToQuery } from '../../filters';
import { issuableTokens } from '../../tokens';
import { accessLevel, ACCESS, projectApi, projectUrl } from '../../utils';

// Project issue boards (spec E1.12). Open and Closed are implicit lists; the others come from
// the board. No live updates: the board reloads when the window gets the focus back.
export default {
  name: 'ProjectBoard',
  components: { BoardList, EmptyState, FilterBar, GlAlert, GlButton, GlCollapsibleListbox, GlDisclosureDropdown, GlFormCheckbox, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal, PageHeader },
  props: { project: { type: Object, required: true } },
  data: () => ({
    boards: [],
    board: null,
    labels: [],
    blocked: [],
    loading: true,
    refreshing: false,
    error: '',
    drag: null,
    moving: 0,
    lastTokens: null,
    addUsers: [],
    addMilestones: null,
    addTerm: '',
    addTimer: null,
    searching: false,
    form: { show: false, id: null, name: '', open: true, closed: true, saving: false, error: '' },
  }),
  computed: {
    canEdit() {
      return accessLevel(this.project) >= ACCESS.REPORTER;
    },
    columns() {
      return this.board ? boardColumns(this.board) : [];
    },
    filters() {
      return filterQuery(this.$route.query);
    },
    filterTokens() {
      const q = this.$route.query;
      return this.lastTokens && sameFilters(tokensToQuery(this.lastTokens), q) ? this.lastTokens : queryToTokens(q);
    },
    tokenConfigs() {
      return issuableTokens({ project: this.project, labels: () => this.labels });
    },
    boardActions() {
      return [
        { text: 'Edit board', action: () => this.openForm(this.board) },
        { text: 'Create new board', action: () => this.openForm(null) },
        this.boards.length > 1 && { text: 'Delete board', action: this.deleteBoard, variant: 'danger' },
      ].filter(Boolean);
    },
    // Labels, milestones and assignees that have no list on this board yet.
    addItems() {
      const lists = this.board ? this.board.lists : [];
      const has = (type, id) => lists.some((l) => l.list_type === type && (l[type] || {}).id === id);
      const t = this.addTerm.toLowerCase();
      const group = (text, type, items, name) => ({
        text,
        options: items.filter((x) => !has(type, x.id) && name(x).toLowerCase().includes(t)).map((x) => ({ value: `${type}:${x.id}`, text: name(x) })),
      });
      return [
        group('Labels', 'label', this.labels, (l) => l.name),
        group('Assignees', 'assignee', this.addUsers, (u) => `${u.name} (@${u.username})`),
        group('Milestones', 'milestone', this.addMilestones || [], (m) => m.title),
      ].filter((g) => g.options.length);
    },
  },
  watch: {
    '$route.params.board_id': { handler: 'load', immediate: true },
  },
  mounted() {
    window.addEventListener('focus', this.onFocus);
  },
  beforeDestroy() {
    window.removeEventListener('focus', this.onFocus);
    clearTimeout(this.addTimer);
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    list(col) {
      return (this.$refs[`list-${col.id}`] || [])[0];
    },
    open(id) {
      this.$router.push({ path: this.url(`/-/boards/${id}`), query: this.$route.query }).catch(() => {});
    },
    async load() {
      document.title = `Issue boards · ${this.project.name_with_namespace || this.project.path_with_namespace} · gitrs`;
      this.loading = true;
      this.error = '';
      try {
        const [boards, labels] = await Promise.all([api.get(projectApi(this.project, '/boards')), api.all(projectApi(this.project, '/labels')), this.loadBlocked()]);
        // First visit: GitLab starts every project with a "Development" board.
        if (!boards.length && this.canEdit) boards.push(await api.post(projectApi(this.project, '/boards'), { name: 'Development' }));
        this.boards = boards;
        this.labels = labels;
        const id = Number(this.$route.params.board_id);
        this.board = boards.find((b) => b.id === id) || boards[0] || null;
        if (id && this.board && this.board.id !== id) this.error = 'Board not found: showing the first board.';
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async loadBlocked() {
      this.blocked = await api.get(`/-/projects/${this.project.id}/blocked_issues`).then((r) => r.iids, () => []);
    },
    async reloadBoard() {
      const b = await api.get(projectApi(this.project, `/boards/${this.board.id}`));
      this.board = b;
      this.boards = this.boards.map((x) => (x.id === b.id ? b : x));
    },
    async refresh() {
      if (!this.board || this.drag || this.moving) return;
      this.refreshing = true;
      try {
        await Promise.all([this.reloadBoard(), this.loadBlocked()]);
        await Promise.all(this.columns.map((c) => this.list(c) && this.list(c).reload()));
      } catch (e) {
        this.error = e.message;
      } finally {
        this.refreshing = false;
      }
    },
    onFocus() {
      this.refresh();
    },
    onFilter(tokens, typing) {
      this.lastTokens = tokens;
      const query = { ...this.$route.query };
      FILTER_KEYS.forEach((k) => delete query[k]);
      this.$router[typing ? 'replace' : 'push']({ query: { ...query, ...tokensToQuery(tokens) } }).catch(() => {});
    },
    onDrop({ to, index }) {
      const d = this.drag;
      this.drag = null;
      if (d) this.move(d.issue, d.from, to, index);
    },
    // Keyboard alternative to dragging (card menu).
    onMove({ issue, from, to, position }) {
      const target = this.list(to);
      const others = target ? target.items.filter((i) => i.id !== issue.id) : [];
      // shortcut: "bottom" is the end of the loaded cards; a longer list keeps its unloaded ones below.
      this.move(issue, from, to, position === 'top' ? 0 : others.length);
    },
    // Moves a card at once, then saves: the list fields (movePayload) and the order (reorder).
    async move(issue, from, to, index) {
      const src = this.list(from);
      const dst = this.list(to);
      if (!src || !dst) return;
      if (from.id === to.id && dst.items.indexOf(issue) === index) return;
      src.remove(issue);
      dst.insert(issue, index);
      const order = reorderIds(dst.items, index);
      const body = movePayload(issue, from, to, this.board);
      this.moving += 1;
      try {
        if (body) dst.replace(await api.put(projectApi(this.project, `/issues/${issue.iid}`), body));
        if (order) await api.put(projectApi(this.project, `/issues/${issue.iid}/reorder`), order);
        if (body && (from.list_type === 'closed' || to.list_type === 'closed')) await this.loadBlocked();
      } catch (e) {
        this.error = `Could not move #${issue.iid}: ${e.message}`;
        src.reload();
        if (dst !== src) dst.reload();
      } finally {
        this.moving -= 1;
      }
    },
    async onCreated({ issue, column }) {
      const dst = this.list(column);
      dst.insert(issue, 0);
      // New issues have no manual position yet: put this one where it is shown, on top.
      const order = reorderIds(dst.items, 0);
      if (order) await api.put(projectApi(this.project, `/issues/${issue.iid}/reorder`), order).catch((e) => (this.error = e.message));
    },
    async onListAction({ action, column, index }) {
      const path = projectApi(this.project, `/boards/${this.board.id}/lists/${column.id}`);
      try {
        if (action === 'remove') {
          if (!(await confirmAction({ title: 'Remove list', body: `Remove the "${column.title}" list from this board? Its issues are not changed.`, ok: 'Remove list' }))) return;
          await api.del(path);
        } else {
          await api.put(path, { position: index + (action === 'left' ? -1 : 1) });
        }
        await this.reloadBoard();
      } catch (e) {
        this.error = e.message;
      }
    },
    async loadAdd() {
      this.addTerm = '';
      this.searching = true;
      try {
        const [users, milestones] = await Promise.all([
          api.get(projectApi(this.project, '/members/all'), { per_page: 20 }),
          this.addMilestones || api.all(projectApi(this.project, '/milestones'), { state: 'active', include_ancestors: true }),
        ]);
        this.addUsers = users;
        this.addMilestones = milestones;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.searching = false;
      }
    },
    // Labels and milestones are filtered here; members are searched on the server.
    searchAdd(term) {
      this.addTerm = term;
      clearTimeout(this.addTimer);
      this.addTimer = setTimeout(async () => {
        this.addUsers = await api.get(projectApi(this.project, '/members/all'), { query: term, per_page: 20 }).catch(() => []);
      }, 250);
    },
    async addList(value) {
      const [type, id] = value.split(':');
      try {
        await api.post(projectApi(this.project, `/boards/${this.board.id}/lists`), { [`${type}_id`]: Number(id) });
        await this.reloadBoard();
      } catch (e) {
        this.error = e.message;
      }
    },
    openForm(board) {
      this.form = { show: true, id: board ? board.id : null, name: board ? board.name : '', open: board ? !board.hide_backlog_list : true, closed: board ? !board.hide_closed_list : true, saving: false, error: '' };
    },
    async saveBoard() {
      const f = this.form;
      if (f.saving || !f.name.trim()) return;
      f.saving = true;
      f.error = '';
      try {
        if (f.id) {
          const b = await api.put(projectApi(this.project, `/boards/${f.id}`), { name: f.name.trim(), hide_backlog_list: !f.open, hide_closed_list: !f.closed });
          this.board = b;
          this.boards = this.boards.map((x) => (x.id === b.id ? b : x));
        } else {
          const b = await api.post(projectApi(this.project, '/boards'), { name: f.name.trim() });
          this.boards = [...this.boards, b];
          this.open(b.id);
        }
        f.show = false;
      } catch (e) {
        f.error = e.message;
      } finally {
        f.saving = false;
      }
    },
    async deleteBoard() {
      const b = this.board;
      if (!(await confirmAction({ title: 'Delete board', body: `Delete the "${b.name}" board? Its lists are removed; the issues are not changed.`, ok: 'Delete board' }))) return;
      try {
        await api.del(projectApi(this.project, `/boards/${b.id}`));
        this.boards = this.boards.filter((x) => x.id !== b.id);
        this.open(this.boards[0].id);
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>

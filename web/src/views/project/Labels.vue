<template>
  <div>
    <page-header title="Labels" description="Labels categorize issues and merge requests and make them easy to filter. Star a label to prioritize it.">
      <template v-if="canManage" #actions>
        <gl-button variant="confirm" @click="openForm(null)">New label</gl-button>
      </template>
    </page-header>
    <filter-bar
      v-if="labels.length"
      :value="search"
      placeholder="Filter labels"
      :sort-options="$options.SORTS"
      :sort="sort"
      :direction="direction"
      @search="search = $event"
      @sort="sort = $event.sort; direction = $event.direction"
    />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!labels.length" illustration="labels" title="There are no labels yet" description="Labels help you organize and filter issues and merge requests.">
      <gl-button v-if="canManage" variant="confirm" @click="openForm(null)">New label</gl-button>
    </empty-state>
    <template v-else>
      <template v-for="section in sections">
        <h2 v-if="section.items.length || section.hint" :key="`h-${section.id}`" class="gl-mb-3 gl-mt-5 gl-text-base gl-font-bold">{{ section.title }}</h2>
        <p v-if="!section.items.length && section.hint" :key="`p-${section.id}`" class="gl-text-subtle">{{ section.hint }}</p>
        <ul v-if="section.items.length" :key="section.id" class="app-list">
          <li
            v-for="l in section.items"
            :key="l.id"
            class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-px-4 gl-py-3"
            :class="{ 'label-dragging': dragId === l.id }"
            :draggable="String(section.sortable)"
            @dragstart="dragStart($event, l)"
            @dragover="section.sortable && dragOver($event, l)"
            @drop.prevent
            @dragend="dragEnd"
          >
            <button
              v-if="section.sortable"
              :ref="`handle-${l.id}`"
              type="button"
              class="label-handle"
              :aria-label="`Reorder ${l.name}: use the up and down arrow keys`"
              title="Drag, or use the up and down arrow keys, to reorder"
              @keydown.up.prevent="step(l, -1)"
              @keydown.down.prevent="step(l, 1)"
            >
              <gl-icon name="grip" />
            </button>
            <gl-button
              v-if="canPrioritize && own(l)"
              size="small"
              category="tertiary"
              :icon="l.priority !== null ? 'star' : 'star-o'"
              :aria-label="l.priority !== null ? `Remove ${l.name} from priority` : `Prioritize ${l.name}`"
              :title="l.priority !== null ? 'Remove from priority' : 'Prioritize label'"
              :aria-pressed="String(l.priority !== null)"
              @click="togglePriority(l)"
            />
            <div class="gl-w-30"><label-badge :name="l.name" :labels="labels" /></div>
            <div class="gl-min-w-0 gl-grow gl-text-subtle">
              <gl-badge v-if="!own(l)" variant="neutral" class="gl-mr-2" title="Defined in a group above this project: edit it there">Group label</gl-badge>{{ l.description }}
            </div>
            <router-link v-if="!project || project.issues_enabled !== false" :to="{ path: url('/-/issues'), query: { labels: l.name } }" class="gl-text-sm">
              {{ l.open_issues_count || 0 }} open issues
            </router-link>
            <router-link v-if="!project || project.merge_requests_enabled !== false" :to="{ path: url('/-/merge_requests'), query: { labels: l.name } }" class="gl-text-sm">
              {{ l.open_merge_requests_count || 0 }} open merge requests
            </router-link>
            <template v-if="canManage && own(l)">
              <gl-button size="small" icon="pencil" :aria-label="`Edit ${l.name}`" title="Edit" @click="openForm(l)" />
              <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Delete ${l.name}`" title="Delete" @click="remove(l)" />
            </template>
          </li>
        </ul>
      </template>
      <p v-if="search && !sections.some((s) => s.items.length)" class="gl-text-subtle">No labels match "{{ search }}".</p>
    </template>

    <gl-modal v-model="showForm" modal-id="label-form" :title="editing ? 'Edit label' : 'New label'" :action-primary="{ text: editing ? 'Save changes' : 'Create label', attributes: { variant: 'confirm', loading: saving } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="save">
      <gl-form-group label="Title" label-for="label-name" description="Use scope::name for a scoped label: an issue or merge request can have only one label per scope.">
        <gl-form-input id="label-name" v-model="form.name" />
      </gl-form-group>
      <gl-form-group label="Description" label-for="label-desc">
        <gl-form-input id="label-desc" v-model="form.description" />
      </gl-form-group>
      <gl-form-group label="Background color" label-for="label-color">
        <div class="gl-flex gl-items-center gl-gap-3">
          <input id="label-color" v-model="form.color" type="color" class="gl-h-7 gl-w-10 gl-border-0 gl-bg-transparent gl-p-0" />
          <gl-form-input v-model="form.color" class="gl-w-15" aria-label="Color hex value" />
          <gl-label :background-color="form.color" :title="form.name || 'Preview'" :scoped="(form.name || '').includes('::')" />
        </div>
      </gl-form-group>
      <p v-if="formError" class="gl-text-danger">{{ formError }}</p>
    </gl-modal>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlIcon, GlLabel, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import { confirmAction } from '../../confirm';
import EmptyState from '../../components/EmptyState.vue';
import FilterBar from '../../components/FilterBar.vue';
import LabelBadge from '../../components/LabelBadge.vue';
import { ACCESS, scopeOf } from '../../utils';

const byPriority = (a, b) => a.priority - b.priority || a.name.localeCompare(b.name);

// Also the group page (/groups/<path>/-/labels): group labels have no priority.
export default {
  name: 'ProjectLabels',
  components: { PageHeader, EmptyState, FilterBar, GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlIcon, GlLabel, GlLoadingIcon, GlModal, LabelBadge },
  // Labels carry no creation date: ids grow with creation, so they give the same order.
  SORTS: [
    { value: 'name', text: 'Name' },
    { value: 'id', text: 'Created date' },
  ],
  props: { project: { type: Object, default: null }, group: { type: Object, default: null } },
  data: () => ({ labels: [], loading: true, error: '', search: '', sort: 'name', direction: 'asc', dragId: null, dragFrom: '', dragOrder: null, showForm: false, editing: null, form: {}, saving: false, formError: '' }),
  computed: {
    scope() {
      return scopeOf(this);
    },
    canManage() {
      return this.scope.level >= ACCESS.REPORTER;
    },
    canPrioritize() {
      return this.canManage && !this.group;
    },
    visible() {
      const t = this.search.toLowerCase();
      return this.labels.filter((l) => l.name.toLowerCase().includes(t) || (l.description || '').toLowerCase().includes(t));
    },
    // While dragging, the order being shown (saved on drop).
    prioritized() {
      return this.dragOrder || this.labels.filter((l) => l.priority !== null).sort(byPriority);
    },
    sections() {
      const dir = this.direction === 'asc' ? 1 : -1;
      const cmp = this.sort === 'id' ? (a, b) => (a.id - b.id) * dir : (a, b) => a.name.localeCompare(b.name) * dir;
      return [
        {
          id: 'prioritized',
          title: 'Prioritized labels',
          hint: this.canPrioritize && !this.search ? 'Star labels to start sorting by priority.' : '',
          // Reordering needs the whole list in view.
          sortable: this.canPrioritize && !this.search,
          items: this.prioritized.filter((l) => this.visible.includes(l)),
        },
        { id: 'other', title: this.prioritized.length ? 'Other labels' : 'All labels', sortable: false, items: this.visible.filter((l) => l.priority === null).sort(cmp) },
      ];
    },
  },
  created() {
    this.load();
  },
  methods: {
    url(s) {
      return this.scope.url(s);
    },
    // A project lists the labels of the groups above too; only its own can be changed from here.
    own(l) {
      return Boolean(this.group) || l.is_project_label !== false;
    },
    async load() {
      this.loading = true;
      try {
        this.labels = await api.all(this.scope.api('/labels'), { with_counts: true, include_ancestor_groups: this.group ? false : undefined });
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async togglePriority(l) {
      try {
        const priority = l.priority === null ? Math.max(-1, ...this.prioritized.map((x) => x.priority)) + 1 : null;
        await api.put(this.scope.api(`/labels/${l.id}`), { priority });
        l.priority = priority;
      } catch (e) {
        this.error = e.message;
      }
    },
    // Writes priority = position for every prioritized label whose position changed.
    async saveOrder(order) {
      const changed = order.map((l, i) => [l, i]).filter(([l, i]) => l.priority !== i);
      changed.forEach(([l, i]) => {
        l.priority = i;
      });
      try {
        await Promise.all(changed.map(([l, i]) => api.put(this.scope.api(`/labels/${l.id}`), { priority: i })));
      } catch (e) {
        this.error = e.message;
        this.load();
      }
    },
    move(order, l, to) {
      const list = order.filter((x) => x !== l);
      list.splice(Math.max(0, Math.min(to, list.length)), 0, l);
      return list;
    },
    step(l, delta) {
      const order = this.prioritized;
      const from = order.indexOf(l);
      if (from + delta < 0 || from + delta >= order.length) return;
      this.saveOrder(this.move(order, l, from + delta));
      this.$nextTick(() => this.$refs[`handle-${l.id}`][0].focus());
    },
    dragStart(e, l) {
      this.dragId = l.id;
      this.dragOrder = [...this.prioritized];
      this.dragFrom = this.dragOrder.map((x) => x.id).join();
      e.dataTransfer.effectAllowed = 'move';
      e.dataTransfer.setData('text/plain', l.name); // Firefox starts a drag only with data set
    },
    // Live reordering while dragging over another prioritized label.
    dragOver(e, target) {
      if (!this.dragOrder) return;
      e.preventDefault();
      const dragged = this.dragOrder.find((x) => x.id === this.dragId);
      if (dragged && dragged !== target) this.dragOrder = this.move(this.dragOrder, dragged, this.dragOrder.indexOf(target));
    },
    dragEnd() {
      const order = this.dragOrder;
      this.dragOrder = null;
      this.dragId = null;
      if (order && order.map((x) => x.id).join() !== this.dragFrom) this.saveOrder(order);
    },
    openForm(label) {
      this.editing = label;
      this.form = label ? { name: label.name, description: label.description || '', color: label.color } : { name: '', description: '', color: '#6699cc' };
      this.formError = '';
      this.showForm = true;
    },
    async save() {
      this.saving = true;
      this.formError = '';
      try {
        if (this.editing) {
          await api.put(this.scope.api(`/labels/${this.editing.id}`), { new_name: this.form.name, description: this.form.description, color: this.form.color });
        } else {
          await api.post(this.scope.api('/labels'), this.form);
        }
        this.showForm = false;
        this.load();
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove(l) {
      if (!(await confirmAction({ title: 'Delete label', body: `Delete label "${l.name}"? It will be removed from all issues and merge requests.`, ok: 'Delete label' }))) return;
      try {
        await api.del(this.scope.api(`/labels/${l.id}`));
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>

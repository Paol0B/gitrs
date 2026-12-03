<template>
  <div>
    <page-header title="Project members" description="Who can access this project, and with which role. The namespace owner is always Owner." />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <div v-if="canManage" class="app-card gl-mb-5 gl-flex gl-flex-wrap gl-items-end gl-gap-3 gl-p-4">
      <gl-form-group label="Invite member" class="gl-mb-0">
        <user-select v-model="newUser" :multiple="false" header-text="Select user" placeholder="Search for a user" />
      </gl-form-group>
      <gl-form-group label="Role" label-for="new-role" class="gl-mb-0">
        <gl-form-select id="new-role" v-model="newLevel" :options="levels" />
      </gl-form-group>
      <gl-button variant="confirm" :disabled="!newUser.length" :loading="adding" @click="add">Invite</gl-button>
    </div>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-table v-else :items="members" :fields="fields" stacked="md">
      <template #cell(user)="{ item }">
        <user-link :user="item" show-username />
      </template>
      <template #cell(role)="{ item }">
        <gl-form-select
          v-if="canManage && direct.has(item.id) && item.access_level < 50"
          :value="item.access_level"
          :options="levels"
          class="gl-w-20"
          :aria-label="`Role of ${item.username}`"
          @change="update(item, $event)"
        />
        <span v-else>{{ ACCESS_NAMES[item.access_level] || item.access_level }}</span>
      </template>
      <template #cell(since)="{ item }"><time-ago :date="item.created_at" /></template>
      <template #cell(actions)="{ item }">
        <gl-button
          v-if="canManage && direct.has(item.id) && item.access_level < 50"
          size="small"
          icon="remove"
          variant="danger"
          category="secondary"
          :aria-label="`Remove ${item.username}`"
          title="Remove member"
          @click="remove(item)"
        />
      </template>
    </gl-table>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlFormGroup, GlFormSelect, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../../../api';
import PageHeader from '../../../components/PageHeader.vue';
import { confirmAction } from '../../../confirm';
import TimeAgo from '../../../components/TimeAgo.vue';
import UserLink from '../../../components/UserLink.vue';
import UserSelect from '../../../components/UserSelect.vue';
import { accessLevel, ACCESS, ACCESS_NAMES, MEMBER_LEVELS, projectApi } from '../../../utils';

export default {
  name: 'ProjectSettingsMembers',
  components: { PageHeader, GlAlert, GlButton, GlFormGroup, GlFormSelect, GlLoadingIcon, GlTable, TimeAgo, UserLink, UserSelect },
  props: { project: { type: Object, required: true } },
  data: () => ({
    ACCESS_NAMES, levels: MEMBER_LEVELS, members: [], direct: new Set(), loading: true, error: '',
    newUser: [], newLevel: 30, adding: false,
    fields: [
      { key: 'user', label: 'Account' },
      { key: 'role', label: 'Role' },
      { key: 'since', label: 'Member since' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    canManage() {
      return accessLevel(this.project) >= ACCESS.MAINTAINER;
    },
  },
  created() {
    this.load();
  },
  methods: {
    async load() {
      this.loading = true;
      try {
        const [all, direct] = await Promise.all([api.all(projectApi(this.project, '/members/all')), api.all(projectApi(this.project, '/members'))]);
        this.members = all;
        this.direct = new Set(direct.map((m) => m.id));
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async add() {
      this.adding = true;
      try {
        await api.post(projectApi(this.project, '/members'), { user_id: this.newUser[0].id, access_level: this.newLevel });
        this.newUser = [];
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.adding = false;
      }
    },
    async update(member, level) {
      try {
        await api.put(projectApi(this.project, `/members/${member.id}`), { access_level: level });
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async remove(member) {
      if (!(await confirmAction({ title: 'Remove member', body: `Remove ${member.name} (@${member.username}) from this project?`, ok: 'Remove member' }))) return;
      try {
        await api.del(projectApi(this.project, `/members/${member.id}`));
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>

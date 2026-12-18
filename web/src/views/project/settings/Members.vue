<template>
  <div>
    <page-header v-if="group" title="Group members" description="Who can access this group, its subgroups and their projects, and with which role. Members of parent groups are inherited.">
      <template v-if="canManage" #actions><gl-button variant="confirm" @click="showInvite = !showInvite">Invite member</gl-button></template>
    </page-header>
    <page-header v-else title="Project members" description="Who can access this project, and with which role. The namespace owner is always Owner; members of the groups above are inherited.">
      <template v-if="canManage" #actions><gl-button variant="confirm" @click="showInvite = !showInvite">Invite member</gl-button></template>
    </page-header>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <div v-if="canManage && showInvite" class="settings-add gl-mb-5 gl-flex gl-flex-wrap gl-items-end gl-gap-3">
      <gl-form-group label="Invite member" class="gl-mb-0">
        <user-select v-model="newUser" :multiple="false" header-text="Select user" placeholder="Search for a user" />
      </gl-form-group>
      <gl-form-group label="Role" label-for="new-role" class="gl-mb-0">
        <gl-form-select id="new-role" v-model="newLevel" :options="levels" />
      </gl-form-group>
      <gl-button variant="confirm" :disabled="!newUser.length" :loading="adding" @click="add">Invite</gl-button>
      <gl-button @click="showInvite = false">Cancel</gl-button>
    </div>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-table v-else :items="members" :fields="fields" stacked="md">
      <template #cell(user)="{ item }">
        <user-link :user="item" show-username />
      </template>
      <template #cell(role)="{ item }">
        <gl-form-select
          v-if="editable(item)"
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
          v-if="editable(item) || leavable(item)"
          size="small"
          icon="remove"
          variant="danger"
          category="secondary"
          :aria-label="leavable(item) ? 'Leave group' : `Remove ${item.username}`"
          :title="leavable(item) ? 'Leave group' : 'Remove member'"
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
import { session } from '../../../session';
import { ACCESS, ACCESS_NAMES, MEMBER_LEVELS, scopeOf } from '../../../utils';

// Also the group page (/groups/<path>/-/group_members): there Owners grant Owner, and anyone leaves.
export default {
  name: 'ProjectSettingsMembers',
  components: { PageHeader, GlAlert, GlButton, GlFormGroup, GlFormSelect, GlLoadingIcon, GlTable, TimeAgo, UserLink, UserSelect },
  props: { project: { type: Object, default: null }, group: { type: Object, default: null } },
  data: () => ({
    ACCESS_NAMES, members: [], direct: new Set(), loading: true, error: '',
    newUser: [], newLevel: 30, adding: false, showInvite: false,
    fields: [
      { key: 'user', label: 'Account' },
      { key: 'role', label: 'Role' },
      { key: 'since', label: 'Member since' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    scope() {
      return scopeOf(this);
    },
    canManage() {
      return this.scope.level >= ACCESS.MAINTAINER;
    },
    levels() {
      return this.group && this.scope.level >= ACCESS.OWNER ? [...MEMBER_LEVELS, { value: ACCESS.OWNER, text: ACCESS_NAMES[ACCESS.OWNER] }] : MEMBER_LEVELS;
    },
  },
  created() {
    this.load();
  },
  methods: {
    // A project's Owner is its namespace owner; a group's Owners are changed by Owners only.
    editable(m) {
      return this.canManage && this.direct.has(m.id) && (m.access_level < ACCESS.OWNER || Boolean(this.group && this.scope.level >= ACCESS.OWNER));
    },
    leavable(m) {
      return Boolean(this.group && session.user && m.id === session.user.id && this.direct.has(m.id));
    },
    async load() {
      this.loading = true;
      try {
        const [all, direct] = await Promise.all([api.all(this.scope.api('/members/all')), api.all(this.scope.api('/members'))]);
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
        await api.post(this.scope.api('/members'), { user_id: this.newUser[0].id, access_level: this.newLevel });
        this.newUser = [];
        this.showInvite = false;
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.adding = false;
      }
    },
    async update(member, level) {
      try {
        await api.put(this.scope.api(`/members/${member.id}`), { access_level: level });
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async remove(member) {
      const leave = this.leavable(member);
      const ask = leave
        ? { title: 'Leave group', body: `Leave ${this.group.full_name}? You lose the access it gives you.`, ok: 'Leave group' }
        : { title: 'Remove member', body: `Remove ${member.name} (@${member.username}) from this ${this.group ? 'group' : 'project'}?`, ok: 'Remove member' };
      if (!(await confirmAction(ask))) return;
      try {
        await api.del(this.scope.api(`/members/${member.id}`));
        if (leave) this.$router.push('/dashboard/groups').catch(() => {});
        else await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>

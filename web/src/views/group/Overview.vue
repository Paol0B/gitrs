<template>
  <div>
    <div class="gl-mb-5 gl-flex gl-flex-wrap gl-items-start gl-gap-4">
      <gl-avatar :size="64" shape="rect" :src="avatarSrc(group.avatar_url)" :entity-name="group.name" :entity-id="group.id" />
      <div class="gl-min-w-0 gl-grow">
        <h1 class="gl-m-0 gl-flex gl-items-center gl-gap-2 gl-text-size-h1">
          {{ group.name }}
          <gl-icon :name="visibility.icon" variant="subtle" :aria-label="visibility.text" :title="visibility.text" />
        </h1>
        <p class="gl-m-0 gl-text-subtle">
          {{ group.full_path }} · Group ID: {{ group.id }}<template v-if="members !== null"> · <router-link :to="url('/-/group_members')">{{ members }} {{ members === 1 ? 'member' : 'members' }}</router-link></template>
        </p>
        <p v-if="group.description" class="gl-mb-0 gl-mt-2">{{ group.description }}</p>
      </div>
      <div v-if="canCreate" class="gl-flex gl-flex-wrap gl-gap-2">
        <gl-button :to="{ path: '/groups/new', query: { parent_id: group.id } }">New subgroup</gl-button>
        <gl-button variant="confirm" :to="{ path: '/projects/new', query: { namespace_id: group.id } }">New project</gl-button>
      </div>
    </div>
    <h2 class="gl-heading-3">Subgroups and projects</h2>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <group-tree v-else :groups="subgroups" :projects="projects" empty="This group has no subgroups or projects you can see." />
  </div>
</template>

<script>
import { GlAlert, GlAvatar, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import GroupTree from '../../components/GroupTree.vue';
import { groupUrl } from '../../paths';
import { ACCESS, avatarSrc, groupApi, groupLevel, visibilityOf } from '../../utils';

// /groups/<path>: header, then the tree of subgroups and projects.
export default {
  name: 'GroupOverview',
  components: { GlAlert, GlAvatar, GlButton, GlIcon, GlLoadingIcon, GroupTree },
  props: { group: { type: Object, required: true } },
  data: () => ({ subgroups: [], projects: [], members: null, loading: true, error: '' }),
  computed: {
    visibility() {
      return visibilityOf(this.group);
    },
    // Subgroups and projects need Maintainer of the group.
    canCreate() {
      return groupLevel(this.group) >= ACCESS.MAINTAINER;
    },
  },
  watch: {
    'group.id': { handler: 'load', immediate: true },
  },
  methods: {
    avatarSrc,
    url(s) {
      return groupUrl(this.group, s);
    },
    async load() {
      this.loading = true;
      this.error = '';
      api.page(groupApi(this.group, '/members/all'), { per_page: 1 }).then((r) => {
        this.members = r.total;
      }, () => {});
      try {
        [this.subgroups, this.projects] = await Promise.all([
          api.all(groupApi(this.group, '/subgroups')),
          api.all(groupApi(this.group, '/projects'), { order_by: 'name', sort: 'asc' }),
        ]);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>

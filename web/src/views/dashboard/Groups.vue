<template>
  <div class="page">
    <page-header title="Groups" description="Groups you are a member of, directly or through a parent group.">
      <template #actions>
        <gl-button variant="confirm" to="/groups/new">New group</gl-button>
      </template>
    </page-header>
    <filter-bar :value="$route.query.search || ''" placeholder="Filter by name" @search="search" />
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <group-tree v-else :groups="groups" :expandable="false" :empty="$route.query.search ? 'No groups match your search' : 'You are not a member of any group yet'" />
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import FilterBar from '../../components/FilterBar.vue';
import GroupTree from '../../components/GroupTree.vue';
import PageHeader from '../../components/PageHeader.vue';
import Pager from '../../components/Pager.vue';

export default {
  name: 'DashboardGroups',
  components: { FilterBar, GlAlert, GlButton, GlLoadingIcon, GroupTree, PageHeader, Pager },
  data: () => ({ groups: [], pageInfo: null, loading: true, error: '' }),
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    search(term) {
      this.$router.push({ query: { ...this.$route.query, search: term || undefined, page: undefined } }).catch(() => {});
    },
    async load() {
      document.title = 'Groups · gitrs';
      this.loading = true;
      this.error = '';
      try {
        const r = await api.page('/groups', { search: this.$route.query.search, order_by: 'name', page: this.$route.query.page || 1, per_page: 20 });
        this.groups = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>

<template>
  <gl-pagination
    v-if="visible"
    :value="info.page"
    :per-page="info.perPage"
    :total-items="info.total || 0"
    :prev-page="info.prevPage"
    :next-page="info.nextPage"
    align="center"
    class="gl-mt-5"
    @input="go"
  />
</template>

<script>
import { GlPagination } from '@gitlab/ui';

// Pagination driven by the ?page= query; `info` comes from api.page().
export default {
  name: 'Pager',
  components: { GlPagination },
  props: { info: { type: Object, default: null } },
  computed: {
    visible() {
      const i = this.info;
      if (!i) return false;
      return i.total !== null ? i.totalPages > 1 : Boolean(i.nextPage || i.page > 1);
    },
  },
  methods: {
    go(page) {
      this.$router.push({ query: { ...this.$route.query, page: String(page) } }).catch(() => {});
    },
  },
};
</script>

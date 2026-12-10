<template>
  <div class="page"><issuable-list kind="merge_requests" /></div>
</template>

<script>
import IssuableList from '../../components/IssuableList.vue';

export default {
  name: 'DashboardMergeRequests',
  components: { IssuableList },
  created() {
    document.title = 'Merge requests · gitrs';
  },
};
</script>

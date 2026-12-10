<template>
  <div class="page"><issuable-list kind="issues" /></div>
</template>

<script>
import IssuableList from '../../components/IssuableList.vue';

export default {
  name: 'DashboardIssues',
  components: { IssuableList },
  created() {
    document.title = 'Issues · gitrs';
  },
};
</script>

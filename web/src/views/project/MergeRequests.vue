<template>
  <issuable-list :project="project" :group="group" kind="merge_requests" />
</template>

<script>
import IssuableList from '../../components/IssuableList.vue';

// Also the group page (/groups/<path>/-/merge_requests).
export default { name: 'ProjectMergeRequests', components: { IssuableList }, props: { project: { type: Object, default: null }, group: { type: Object, default: null } } };
</script>

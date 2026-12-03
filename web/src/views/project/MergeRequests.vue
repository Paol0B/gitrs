<template>
  <issuable-list :project="project" kind="merge_requests" />
</template>

<script>
import IssuableList from '../../components/IssuableList.vue';

export default { name: 'ProjectMergeRequests', components: { IssuableList }, props: { project: { type: Object, required: true } } };
</script>

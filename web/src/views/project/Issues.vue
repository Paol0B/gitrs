<template>
  <issuable-list :project="project" :group="group" kind="issues" />
</template>

<script>
import IssuableList from '../../components/IssuableList.vue';

// Also the group page (/groups/<path>/-/issues).
export default { name: 'ProjectIssues', components: { IssuableList }, props: { project: { type: Object, default: null }, group: { type: Object, default: null } } };
</script>

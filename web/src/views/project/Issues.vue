<template>
  <issuable-list :project="project" kind="issues" />
</template>

<script>
import IssuableList from '../../components/IssuableList.vue';

export default { name: 'ProjectIssues', components: { IssuableList }, props: { project: { type: Object, required: true } } };
</script>

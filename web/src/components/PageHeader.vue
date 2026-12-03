<template>
  <header class="page-header">
    <div class="gl-min-w-0 gl-grow">
      <h1 class="page-title">
        <slot name="title">{{ title }}</slot>
      </h1>
      <p v-if="description || $slots.description" class="page-description">
        <slot name="description">{{ description }}</slot>
      </p>
    </div>
    <div v-if="$slots.actions" class="page-actions"><slot name="actions" /></div>
  </header>
</template>

<script>
// GitLab-style page heading: 24px title, muted description, actions on the right.
export default {
  name: 'PageHeader',
  props: {
    title: { type: String, default: '' },
    description: { type: String, default: '' },
  },
};
</script>

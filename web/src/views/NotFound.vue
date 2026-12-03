<template>
  <div class="page gl-text-center">
    <h1 class="gl-mt-8">404</h1>
    <p class="gl-text-subtle">The page could not be found or you don't have permission to view it.</p>
    <gl-button to="/">Go to the home page</gl-button>
  </div>
</template>

<script>
import { GlButton } from '@gitlab/ui';

export default { name: 'NotFound', components: { GlButton } };
</script>

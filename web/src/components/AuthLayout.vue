<template>
  <div class="auth-page">
    <div class="auth-aurora" aria-hidden="true"><span></span><span></span><span></span></div>
    <main class="auth-main">
      <router-link to="/" class="auth-logo" aria-label="gitrs home"><app-logo :size="56" /></router-link>
      <h1 class="auth-title">{{ title }}</h1>
      <p v-if="subtitle" class="auth-subtitle">{{ subtitle }}</p>
      <div class="auth-card">
        <slot />
      </div>
      <div v-if="$slots.after" class="auth-after"><slot name="after" /></div>
    </main>
    <footer class="auth-footer">
      <router-link to="/explore/projects">Explore</router-link>
      <button type="button" class="auth-link-button" @click="page.help = true">Help</button>
      <span v-if="session.version">gitrs {{ session.version }}</span>
    </footer>
  </div>
</template>

<script>
import { page } from '../page';
import { session } from '../session';
import AppLogo from './AppLogo.vue';

// Full-page layout of sign-in, sign-up and enrollment: logo, title, glass card, footer links,
// over a slow warm aurora (static when the user prefers reduced motion).
export default {
  name: 'AuthLayout',
  components: { AppLogo },
  props: {
    title: { type: String, required: true },
    subtitle: { type: String, default: '' },
  },
  data: () => ({ page, session }),
};
</script>

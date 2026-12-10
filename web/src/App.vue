<template>
  <div class="app-root" :class="{ 'no-sidebar': !ctx }">
    <!-- Sign-in, sign-up and enrollment pages bring their own full-page layout. -->
    <router-view v-if="bare" />
    <template v-else>
    <a href="#content" class="app-skip">Skip to main content</a>
    <top-bar ref="top" :has-sidebar="Boolean(ctx)" />
    <div class="app-body">
      <app-sidebar v-if="ctx" :ctx="ctx" />
      <div v-if="ctx && page.sidebarOpen" class="app-sidebar-backdrop" @click="page.sidebarOpen = false"></div>
      <main id="content" class="app-panel" tabindex="-1">
        <gl-alert v-if="session.error" variant="danger" :dismissible="false" class="gl-m-4">{{ session.error }}</gl-alert>
        <breadcrumbs v-if="ctx" :ctx="ctx" />
        <router-view />
      </main>
    </div>
    </template>
    <help-modal v-if="helpLoaded" v-model="page.help" />
  </div>
</template>

<script>
import { GlAlert } from '@gitlab/ui';
import AppSidebar from './components/AppSidebar.vue';
import Breadcrumbs from './components/Breadcrumbs.vue';
import TopBar from './components/TopBar.vue';
import { navContext } from './nav';
import { page } from './page';
import { session } from './session';

const typing = (el) => el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));

export default {
  name: 'App',
  components: { AppSidebar, Breadcrumbs, GlAlert, HelpModal: () => import('./components/HelpModal.vue'), TopBar },
  data: () => ({ session, page, helpLoaded: false }),
  watch: {
    // The help dialog (and GlModal) loads on first use.
    'page.help': function onHelp(v) {
      if (v) this.helpLoaded = true;
    },
  },
  computed: {
    bare() {
      return this.$route.matched.some((r) => r.meta.bare);
    },
    ctx() {
      return navContext(this.$route, page.project, page.group);
    },
  },
  mounted() {
    document.addEventListener('keydown', this.shortcut);
  },
  beforeDestroy() {
    document.removeEventListener('keydown', this.shortcut);
  },
  methods: {
    // Global shortcuts: "/" focuses search, "?" opens help (not while typing).
    shortcut(e) {
      if (e.ctrlKey || e.metaKey || e.altKey || typing(e.target) || document.querySelector('.modal.show')) return;
      if (e.key === '/' && this.$refs.top) {
        e.preventDefault();
        this.$refs.top.focusSearch();
      } else if (e.key === '?') {
        e.preventDefault();
        page.help = true;
      }
    },
  },
};
</script>

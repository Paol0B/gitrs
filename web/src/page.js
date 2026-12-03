import { reactive } from 'vue';

// Page-level state shared by the shell (sidebar, breadcrumb, help) and the project layout.
export const page = reactive({ project: null, help: false, sidebarOpen: false });

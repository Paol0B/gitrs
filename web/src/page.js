import { reactive } from 'vue';

// Page-level state shared by the shell (sidebar, breadcrumb, help) and the project and group layouts.
export const page = reactive({ project: null, group: null, help: false, sidebarOpen: false });

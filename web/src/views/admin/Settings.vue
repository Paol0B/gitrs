<template>
  <div class="page">
    <page-header title="Settings" description="Instance-wide settings and read-only configuration." />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="!settings" size="md" class="gl-my-5" />
    <template v-else>
      <settings-block title="Sign-up restrictions" expanded>
        <gl-toggle
          :value="settings.registration_open"
          :is-loading="saving"
          label="Allow anyone to register an account"
          help="When off, accounts are created by administrators and activated with an enrollment link."
          @change="setRegistration"
        />
      </settings-block>
      <settings-block title="Instance information" description="Read-only. Change these values in the gitrs configuration file or environment and restart.">
        <table class="table gl-table gl-max-w-limited">
          <tbody>
            <tr><th class="gl-w-1/3">Version</th><td>{{ settings.version }}</td></tr>
            <tr><th>External URL</th><td>{{ settings.external_url }}</td></tr>
            <tr v-for="row in rows" :key="row.key">
              <th class="gl-font-monospace">{{ row.key }}</th>
              <td class="gl-font-monospace">{{ row.value }}</td>
            </tr>
          </tbody>
        </table>
      </settings-block>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlLoadingIcon, GlToggle } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import SettingsBlock from '../../components/SettingsBlock.vue';
import { loadSession } from '../../session';

export default {
  name: 'AdminSettings',
  components: { PageHeader, SettingsBlock, GlAlert, GlLoadingIcon, GlToggle },
  data: () => ({ settings: null, saving: false, error: '' }),
  computed: {
    // limits.* and ci.* flattened to "section.key" rows.
    rows() {
      const out = [];
      ['limits', 'ci'].forEach((section) => {
        Object.entries(this.settings[section] || {}).forEach(([k, v]) => {
          out.push({ key: `${section}.${k}`, value: typeof v === 'object' ? JSON.stringify(v) : String(v) });
        });
      });
      return out;
    },
  },
  async created() {
    document.title = 'Settings · Admin · gitrs';
    try {
      this.settings = await api.get('/-/admin/settings');
    } catch (e) {
      this.error = e.message;
    }
  },
  methods: {
    async setRegistration(open) {
      this.saving = true;
      try {
        await api.put('/-/admin/settings', { registration_open: open });
        this.settings = { ...this.settings, registration_open: open };
        await loadSession();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>

<template>
  <div class="page">
    <page-header title="Profile" description="This information appears on your profile and next to your activity." />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="saved" variant="success" class="gl-mb-4" @dismiss="saved = false">Profile updated.</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <template v-else>
      <section class="settings-section">
        <div>
          <h2>Public avatar</h2>
          <p class="settings-help">Shown next to your name everywhere: issues, merge requests, comments and members lists. Maximum 200 KB.</p>
        </div>
        <avatar-picker
          :src="session.user.avatar_url"
          :entity-name="session.user.name || session.user.username"
          :entity-id="session.user.id"
          shape="circle"
          upload-path="/user/avatar"
          remove-path="/-/profile/avatar"
          @changed="session.user.avatar_url = $event"
        />
      </section>
      <section class="settings-section">
        <div>
          <h2>Main settings</h2>
          <p class="settings-help">Your name and contact details. The username is your namespace and cannot be changed.</p>
        </div>
        <gl-form @submit.prevent="save">
          <div class="gl-grid gl-gap-x-5 md:gl-grid-cols-2">
            <gl-form-group label="Username" label-for="username">
              <gl-form-input id="username" :value="session.user.username" disabled />
            </gl-form-group>
            <gl-form-group label="Full name" label-for="name">
              <gl-form-input id="name" v-model="form.name" required />
            </gl-form-group>
          </div>
          <gl-form-group label="Public email" label-for="email" description="Shown on your profile page. Leave empty to keep it private.">
            <gl-form-input id="email" v-model="form.public_email" type="email" />
          </gl-form-group>
          <gl-form-group label="Bio" label-for="bio" description="Tell others a little about yourself.">
            <gl-form-textarea id="bio" v-model="form.bio" rows="4" />
          </gl-form-group>
          <gl-button type="submit" variant="confirm" :loading="saving">Update profile settings</gl-button>
        </gl-form>
      </section>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormTextarea, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import AvatarPicker from '../../components/AvatarPicker.vue';
import PageHeader from '../../components/PageHeader.vue';
import { loadSession, session } from '../../session';

export default {
  name: 'ProfileSettings',
  components: { AvatarPicker, PageHeader, GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormTextarea, GlLoadingIcon },
  data: () => ({ session, form: { name: '', public_email: '', bio: '' }, loading: true, saving: false, saved: false, error: '' }),
  async created() {
    document.title = 'Profile · gitrs';
    try {
      const u = await api.get('/user');
      this.form = { name: u.name || '', public_email: u.public_email || '', bio: u.bio || '' };
    } catch (e) {
      this.error = e.message;
    } finally {
      this.loading = false;
    }
  },
  methods: {
    async save() {
      this.saving = true;
      this.error = '';
      this.saved = false;
      try {
        await api.put('/-/profile', this.form);
        await loadSession();
        this.saved = true;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>

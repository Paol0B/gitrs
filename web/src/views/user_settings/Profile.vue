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
          <div class="gl-grid gl-gap-x-5 md:gl-grid-cols-2">
            <gl-form-group label="Pronouns" label-for="pronouns" description="Shown on your profile and next to your name.">
              <gl-form-input id="pronouns" v-model="form.pronouns" maxlength="255" />
            </gl-form-group>
            <gl-form-group label="Location" label-for="location">
              <gl-form-input id="location" v-model="form.location" maxlength="255" />
            </gl-form-group>
            <gl-form-group label="Job title" label-for="job-title">
              <gl-form-input id="job-title" v-model="form.job_title" maxlength="255" />
            </gl-form-group>
            <gl-form-group label="Organization" label-for="organization">
              <gl-form-input id="organization" v-model="form.organization" maxlength="255" />
            </gl-form-group>
          </div>
          <gl-form-group label="Website" label-for="website">
            <gl-form-input id="website" v-model="form.website_url" type="url" placeholder="https://example.com" maxlength="255" />
          </gl-form-group>
          <gl-form-group label="Public email" label-for="email">
            <gl-form-select id="email" v-model="form.public_email" :options="publicEmails" />
            <template #description>Shown on your profile page. Only confirmed addresses can be chosen: <router-link to="/-/user_settings/emails">manage emails</router-link>.</template>
          </gl-form-group>
          <gl-form-group label="Commit email" label-for="commit-email" description="Author and committer address of the commits you make in the web interface (file edits, merges).">
            <gl-form-select id="commit-email" v-model="form.commit_email_id" :options="commitEmails" />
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
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormSelect, GlFormTextarea, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { commitEmailOptions, commitEmailSelection, publicEmailOptions } from '../../identity';
import AvatarPicker from '../../components/AvatarPicker.vue';
import PageHeader from '../../components/PageHeader.vue';
import { loadSession, session } from '../../session';

export default {
  name: 'ProfileSettings',
  components: { AvatarPicker, PageHeader, GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormSelect, GlFormTextarea, GlLoadingIcon },
  data: () => ({ session, form: {}, initial: {}, emails: [], loading: true, saving: false, saved: false, error: '' }),
  computed: {
    host() {
      return new URL(session.externalUrl).hostname;
    },
    publicEmails() {
      return publicEmailOptions(this.emails, this.initial.public_email);
    },
    commitEmails() {
      return commitEmailOptions(this.emails, { username: session.user.username, host: this.host, publicEmail: this.form.public_email });
    },
  },
  async created() {
    document.title = 'Profile · gitrs';
    try {
      const [u, emails] = await Promise.all([api.get('/user'), api.get('/user/emails')]);
      this.emails = emails;
      const text = (k) => u[k] || '';
      this.form = {
        name: text('name'), public_email: text('public_email'), bio: text('bio'), pronouns: text('pronouns'), location: text('location'),
        job_title: text('job_title'), organization: text('organization'), website_url: text('website_url'),
        commit_email_id: commitEmailSelection(u, emails, this.host),
      };
      this.initial = { public_email: this.form.public_email, commit_email_id: this.form.commit_email_id };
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
        // These two are sent only when changed: the commit email selection may be inferred, and a stored
        // public email that is no longer confirmed would make every save fail.
        const body = { ...this.form };
        ['public_email', 'commit_email_id'].forEach((k) => body[k] === this.initial[k] && delete body[k]);
        const u = await api.put('/-/profile', body);
        this.form.commit_email_id = u.commit_email_id;
        this.initial = { public_email: this.form.public_email, commit_email_id: u.commit_email_id };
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

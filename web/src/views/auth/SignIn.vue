<template>
  <auth-layout :title="step === 'password' ? 'Sign in to gitrs' : 'Two-factor authentication'">
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>

    <template v-if="step === 'password'">
      <gl-form @submit.prevent="passwordLogin">
        <gl-form-group label="Username" label-for="username">
          <gl-form-input id="username" v-model="username" name="username" autocomplete="username webauthn" required autofocus />
        </gl-form-group>
        <gl-form-group label="Password" label-for="password" class="gl-mb-2">
          <div class="password-field">
            <gl-form-input id="password" v-model="password" name="password" :type="showPassword ? 'text' : 'password'" autocomplete="current-password" required />
            <gl-button
              class="password-toggle"
              size="small"
              category="tertiary"
              :icon="showPassword ? 'eye-slash' : 'eye'"
              :aria-label="showPassword ? 'Hide password' : 'Show password'"
              :title="showPassword ? 'Hide password' : 'Show password'"
              @click="showPassword = !showPassword"
            />
          </div>
        </gl-form-group>
        <div class="gl-mb-4 gl-text-right">
          <button type="button" class="auth-link-button auth-forgot" :aria-expanded="String(forgot)" @click="forgot = !forgot">
            Forgot your password?
          </button>
          <p v-if="forgot" class="auth-note gl-text-left">
            Passwords never reach the server, so they can't be emailed or reset here. Ask an administrator for a reset link.
          </p>
        </div>
        <div class="auth-stack">
          <gl-button type="submit" variant="confirm" block :loading="busy" :disabled="!username || !password">Sign in</gl-button>
          <gl-button v-if="passkeys" block icon="passkey" :disabled="busy" @click="passkeyLogin">Sign in with a passkey</gl-button>
        </div>
      </gl-form>
      <template v-if="session.oidcProviders.length">
        <div class="auth-divider">or sign in with</div>
        <div class="auth-stack">
          <gl-button v-for="p in session.oidcProviders" :key="p.name" block :icon="providerIcon(p)" :disabled="busy" @click="oidc(p)">
            {{ p.label || p.name }}
          </gl-button>
        </div>
      </template>
    </template>

    <template v-else>
      <p class="gl-text-subtle">Confirm it's you with your second factor.</p>
      <gl-form v-if="methods.includes('totp')" @submit.prevent="totpLogin">
        <gl-form-group label="Authentication code or recovery code" label-for="otp" description="The 6-digit code from your authenticator app, or one of your recovery codes.">
          <gl-form-input id="otp" v-model="code" autocomplete="one-time-code" inputmode="text" required autofocus class="gl-font-monospace" />
        </gl-form-group>
        <gl-button type="submit" variant="confirm" block :loading="busy" :disabled="!code.trim()">Verify code</gl-button>
      </gl-form>
      <template v-if="methods.includes('webauthn')">
        <div v-if="methods.includes('totp')" class="auth-divider">or</div>
        <gl-button block icon="passkey" :loading="busy && !code" @click="passkeySecondFactor">Use a passkey</gl-button>
      </template>
      <gl-button block category="tertiary" class="gl-mt-3" :disabled="busy" @click="cancelMfa">Cancel and sign in again</gl-button>
    </template>

    <template v-if="session.registrationOpen && step === 'password'" #after>
      Don't have an account yet? <router-link to="/users/sign_up">Register now</router-link>
    </template>
  </auth-layout>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput } from '@gitlab/ui';
import { api } from '../../api';
import AuthLayout from '../../components/AuthLayout.vue';
import { LoginError, opaqueLogin, preloadOpaque } from '../../opaque';
import { loadSession, session } from '../../session';
import { safeRedirect, signInError } from '../../utils';
import { credentialToJSON, requestOptions, webauthnSupported } from '../../webauthn';

export default {
  name: 'SignIn',
  components: { AuthLayout, GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput },
  data() {
    return {
      session, step: 'password', username: '', password: '', code: '', methods: [], busy: false,
      error: signInError(this.$route.query.error), passkeys: webauthnSupported(), abort: null, showPassword: false, forgot: false,
    };
  },
  created() {
    document.title = 'Sign in · gitrs';
    preloadOpaque();
    if (session.mfaPending) this.showMfa(session.mfaMethods);
    // Signed in already: the error is about connecting an account from the settings.
    else if (session.user && this.error) this.$router.replace({ path: '/-/user_settings/security', query: { error: this.$route.query.error } }).catch(() => {});
    else if (session.user) this.finish();
  },
  mounted() {
    if (this.step === 'password') this.conditionalPasskey();
  },
  beforeDestroy() {
    if (this.abort) this.abort.abort();
  },
  methods: {
    providerIcon(p) {
      const n = `${p.name} ${p.label || ''}`.toLowerCase();
      return ['github', 'google', 'bitbucket'].find((k) => n.includes(k)) || 'key';
    },
    async finish() {
      await loadSession();
      if (session.mfaPending) {
        this.showMfa(session.mfaMethods);
        return;
      }
      this.$router.replace(safeRedirect(this.$route.query.redirect)).catch(() => {});
    },
    showMfa(methods) {
      if (this.abort) this.abort.abort();
      this.methods = methods && methods.length ? methods : ['totp'];
      this.step = 'mfa';
    },
    fail(e) {
      if (e && e.name === 'AbortError') return;
      if (e && e.name === 'NotAllowedError') this.error = 'The passkey request was cancelled or timed out.';
      else if (e && e.status === 429) this.error = 'Too many attempts. Wait a moment and try again.';
      else this.error = (e && e.message) || 'Sign in failed.';
    },
    async passwordLogin() {
      if (this.abort) this.abort.abort();
      this.busy = true;
      this.error = '';
      try {
        await opaqueLogin(this.username.trim(), this.password);
        this.password = '';
        await this.finish();
      } catch (e) {
        if (e instanceof LoginError) this.error = e.message;
        else this.fail(e.status === 401 ? { message: 'Invalid login or password.' } : e);
      } finally {
        this.busy = false;
      }
    },
    // Passkey autofill in the username field (WebAuthn conditional mediation). Best effort:
    // failures stay silent because the user did not ask for it; the passkey button reports errors.
    async conditionalPasskey() {
      if (!this.passkeys || !window.PublicKeyCredential.isConditionalMediationAvailable) return;
      try {
        if (!(await window.PublicKeyCredential.isConditionalMediationAvailable())) return;
        await this.passkeyCeremony(true);
      } catch {
        // ignored, see above
      }
    },
    async passkeyLogin() {
      if (this.abort) this.abort.abort();
      this.busy = true;
      this.error = '';
      try {
        await this.passkeyCeremony(false);
      } catch (e) {
        this.fail(e);
      } finally {
        this.busy = false;
      }
    },
    async passkeyCeremony(conditional) {
      const start = await api.post('/-/auth/webauthn/login/start');
      this.abort = new AbortController();
      const cred = await navigator.credentials.get({
        publicKey: requestOptions(start.publicKey),
        ...(conditional ? { mediation: 'conditional' } : {}),
        signal: this.abort.signal,
      });
      this.busy = true;
      try {
        await api.post('/-/auth/webauthn/login/finish', { login_id: start.login_id, credential: credentialToJSON(cred) });
        await this.finish();
      } finally {
        this.busy = false;
      }
    },
    oidc(p) {
      const redirect = safeRedirect(this.$route.query.redirect);
      window.location.assign(`/-/auth/oidc/${encodeURIComponent(p.name)}/start?redirect=${encodeURIComponent(redirect)}`);
    },
    async totpLogin() {
      this.busy = true;
      this.error = '';
      try {
        await api.post('/-/auth/mfa/totp', { code: this.code.trim() });
        this.code = '';
        await this.finish();
      } catch (e) {
        this.fail(e.status === 401 ? { message: 'Invalid authentication code.' } : e);
      } finally {
        this.busy = false;
      }
    },
    async passkeySecondFactor() {
      this.busy = true;
      this.error = '';
      try {
        const start = await api.post('/-/auth/mfa/webauthn/start');
        const cred = await navigator.credentials.get({ publicKey: requestOptions(start.publicKey) });
        await api.post('/-/auth/mfa/webauthn/finish', { credential: credentialToJSON(cred) });
        await this.finish();
      } catch (e) {
        this.fail(e);
      } finally {
        this.busy = false;
      }
    },
    async cancelMfa() {
      await api.post('/-/auth/logout').catch(() => {});
      await loadSession().catch(() => {});
      this.step = 'password';
      this.code = '';
      this.$nextTick(() => this.conditionalPasskey());
    },
  },
};
</script>

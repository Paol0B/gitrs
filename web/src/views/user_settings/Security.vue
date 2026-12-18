<template>
  <div class="page">
    <h1 class="gl-mt-0 gl-text-size-h1">Password and authentication</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="notice" variant="success" class="gl-mb-4" @dismiss="notice = ''">{{ notice }}</gl-alert>
    <gl-loading-icon v-if="!sec" size="md" class="gl-my-5" />
    <div v-else class="gl-max-w-limited">
      <!-- Password -->
      <settings-block
        :title="sec.has_password ? 'Change password' : 'Set a password'"
        description="Your password is registered with the OPAQUE protocol and never leaves this browser. Changing it signs out your other sessions."
        expanded
      >
        <gl-form class="gl-max-w-48" @submit.prevent="changePassword">
          <input type="text" name="username" autocomplete="username" :value="session.user.username" class="gl-hidden" readonly aria-hidden="true" tabindex="-1" />
          <gl-form-group label="New password" label-for="pw" :description="`At least ${min} characters.`">
            <gl-form-input id="pw" v-model="pw" type="password" autocomplete="new-password" />
          </gl-form-group>
          <gl-form-group label="Confirm new password" label-for="pw2" :state="pwMismatch ? false : null" invalid-feedback="Passwords do not match.">
            <gl-form-input id="pw2" v-model="pw2" type="password" autocomplete="new-password" :state="pwMismatch ? false : null" />
          </gl-form-group>
          <gl-form-checkbox v-model="revokeTokens" class="gl-mb-4">
            Also revoke my access tokens
            <template #help>Personal access tokens and MCP tokens. Choose this if someone else may have used your account.</template>
          </gl-form-checkbox>
          <gl-button type="submit" variant="confirm" :loading="pwBusy" :disabled="pw.length < min || pw !== pw2">
            {{ sec.has_password ? 'Change password' : 'Set password' }}
          </gl-button>
        </gl-form>
      </settings-block>

      <!-- TOTP -->
      <settings-block title="Two-factor authentication (authenticator app)" description="Require a code from an authenticator app (or a passkey) after your password." expanded>
        <template v-if="sec.totp_enabled">
          <p>
            <gl-badge variant="success" icon="check-circle">Enabled</gl-badge>
            <span class="gl-ml-2 gl-text-subtle">{{ sec.recovery_codes_left }} recovery codes left.</span>
          </p>
          <div class="gl-flex gl-gap-2">
            <gl-button @click="regenerateCodes">Regenerate recovery codes</gl-button>
            <gl-button variant="danger" category="secondary" @click="disableTotp">Disable two-factor authentication</gl-button>
          </div>
        </template>
        <template v-else-if="totpSetup">
          <p>Scan this QR code with your authenticator app, or enter the key manually, then enter the 6-digit code it shows.</p>
          <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-5">
            <img v-if="qr" :src="qr" alt="QR code for the authenticator app" width="200" height="200" />
            <div>
              <div class="gl-text-sm gl-text-subtle">Key</div>
              <code class="gl-break-all">{{ totpSetup.secret }}</code>
            </div>
          </div>
          <gl-form class="gl-flex gl-flex-wrap gl-items-end gl-gap-3" @submit.prevent="enableTotp">
            <gl-form-group label="Verification code" label-for="totp-code" class="gl-mb-0">
              <gl-form-input id="totp-code" v-model="totpCode" autocomplete="one-time-code" inputmode="numeric" class="gl-w-20" />
            </gl-form-group>
            <gl-button type="submit" variant="confirm" :loading="totpBusy" :disabled="!totpCode.trim()">Enable</gl-button>
            <gl-button @click="totpSetup = null">Cancel</gl-button>
          </gl-form>
        </template>
        <gl-button v-else variant="confirm" :loading="totpBusy" @click="setupTotp">Set up authenticator app</gl-button>
        <gl-alert v-if="recoveryCodes" variant="warning" title="Save your recovery codes" class="gl-mt-4" :dismissible="false">
          <p>Each code can be used once to sign in if you lose your device. They are shown only now.</p>
          <pre class="gl-mb-3">{{ recoveryCodes.join('\n') }}</pre>
          <div class="gl-flex gl-gap-2">
            <gl-clipboard-button :text="recoveryCodes.join('\n')" title="Copy codes" />
            <gl-button icon="download" @click="downloadCodes">Download codes</gl-button>
            <gl-button @click="recoveryCodes = null">I have saved my codes</gl-button>
          </div>
        </gl-alert>
      </settings-block>

      <!-- Passkeys -->
      <settings-block title="Passkeys" description="Passkeys sign you in without a password, and work as a second factor.">
        <ul class="gl-mb-4 gl-list-none gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-p-0">
          <li v-if="!sec.passkeys.length" class="gl-p-4 gl-text-subtle">No passkeys registered.</li>
          <li v-for="k in sec.passkeys" :key="k.id" class="gl-flex gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
            <gl-icon name="passkey" />
            <div class="gl-grow">
              <div class="gl-font-bold">{{ k.name }}</div>
              <div class="gl-text-sm gl-text-subtle">
                added <time-ago :date="k.created_at" /> · last used
                <time-ago v-if="k.last_used_at" :date="k.last_used_at" /><span v-else>never</span>
              </div>
            </div>
            <gl-button size="small" variant="danger" category="secondary" @click="removePasskey(k)">Delete</gl-button>
          </li>
        </ul>
        <p v-if="!webauthn" class="gl-text-subtle">This browser does not support passkeys.</p>
        <gl-button v-else-if="!showPasskeyForm" icon="plus" @click="showPasskeyForm = true">Add passkey</gl-button>
        <gl-form v-else class="settings-add gl-flex gl-flex-wrap gl-items-end gl-gap-3" @submit.prevent="addPasskey">
          <gl-form-group label="Passkey name" label-for="pk-name" class="gl-mb-0">
            <gl-form-input id="pk-name" v-model="passkeyName" placeholder="e.g. Laptop" />
          </gl-form-group>
          <gl-button type="submit" variant="confirm" :loading="pkBusy" :disabled="!passkeyName.trim()">Add passkey</gl-button>
          <gl-button @click="showPasskeyForm = false">Cancel</gl-button>
        </gl-form>
      </settings-block>

      <!-- OIDC -->
      <settings-block v-if="session.oidcProviders.length || sec.oidc_identities.length" title="Connected accounts" description="Single sign-on accounts you can sign in with.">
        <ul class="gl-mb-4 gl-list-none gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-p-0">
          <li v-if="!sec.oidc_identities.length" class="gl-p-4 gl-text-subtle">No connected accounts.</li>
          <li v-for="i in sec.oidc_identities" :key="i.id" class="gl-flex gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
            <div class="gl-min-w-0 gl-grow">
              <div class="gl-font-bold">{{ providerLabel(i.provider) }}</div>
              <div class="gl-break-all gl-text-sm gl-text-subtle">{{ i.issuer }} · {{ i.subject }}</div>
            </div>
            <gl-button size="small" variant="danger" category="secondary" @click="unlink(i)">Disconnect</gl-button>
          </li>
        </ul>
        <div class="gl-flex gl-flex-wrap gl-gap-2">
          <gl-button v-for="p in linkable" :key="p.name" @click="link(p)">Connect {{ p.label || p.name }}</gl-button>
        </div>
      </settings-block>
    </div>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlClipboardButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import SettingsBlock from '../../components/SettingsBlock.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { MIN_PASSWORD, opaqueRegister } from '../../opaque';
import { session } from '../../session';
import { download, signInError } from '../../utils';
import { creationOptions, credentialToJSON, webauthnSupported } from '../../webauthn';

export default {
  name: 'SecuritySettings',
  components: { GlAlert, GlBadge, GlButton, GlClipboardButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon, SettingsBlock, TimeAgo },
  data: () => ({
    session, sec: null, error: '', notice: '', min: MIN_PASSWORD,
    pw: '', pw2: '', pwBusy: false, revokeTokens: false,
    totpSetup: null, qr: '', totpCode: '', totpBusy: false, recoveryCodes: null,
    webauthn: webauthnSupported(), passkeyName: '', pkBusy: false, showPasskeyForm: false,
  }),
  computed: {
    pwMismatch() {
      return Boolean(this.pw2) && this.pw !== this.pw2;
    },
    linkable() {
      const linked = new Set(this.sec.oidc_identities.map((i) => i.provider));
      return session.oidcProviders.filter((p) => !linked.has(p.name));
    },
  },
  created() {
    document.title = 'Password and authentication · gitrs';
    this.error = signInError(this.$route.query.error);
    this.load();
  },
  methods: {
    async load() {
      try {
        this.sec = await api.get('/-/profile/security');
      } catch (e) {
        this.error = e.message;
      }
    },
    providerLabel(name) {
      const p = session.oidcProviders.find((x) => x.name === name);
      return (p && p.label) || name;
    },
    async changePassword() {
      this.pwBusy = true;
      this.error = '';
      try {
        await opaqueRegister(
          this.pw,
          (registrationRequest) => api.post('/-/profile/password/start', { registrationRequest }),
          (registrationRecord) => api.post('/-/profile/password/finish', { registrationRecord, revoke_tokens: this.revokeTokens }),
        );
        this.pw = '';
        this.pw2 = '';
        this.notice = this.revokeTokens ? 'Password updated and access tokens revoked.' : 'Password updated.';
        this.revokeTokens = false;
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.pwBusy = false;
      }
    },
    async setupTotp() {
      this.totpBusy = true;
      this.error = '';
      try {
        this.totpSetup = await api.post('/-/profile/totp/setup');
        const QRCode = (await import('qrcode')).default;
        this.qr = await QRCode.toDataURL(this.totpSetup.otpauth_url, { width: 200, margin: 1 });
      } catch (e) {
        this.error = e.message;
      } finally {
        this.totpBusy = false;
      }
    },
    async enableTotp() {
      this.totpBusy = true;
      this.error = '';
      try {
        const r = await api.post('/-/profile/totp/enable', { code: this.totpCode.trim() });
        this.recoveryCodes = r.recovery_codes;
        this.totpSetup = null;
        this.totpCode = '';
        this.qr = '';
        await this.load();
      } catch (e) {
        this.error = e.status === 401 || e.status === 400 ? `Invalid code: ${e.message}` : e.message;
      } finally {
        this.totpBusy = false;
      }
    },
    async disableTotp() {
      if (!(await confirmAction({ title: 'Disable two-factor authentication', body: 'Your account will be protected by the password (or passkeys) only.', ok: 'Disable' }))) return;
      try {
        await api.post('/-/profile/totp/disable');
        this.recoveryCodes = null;
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async regenerateCodes() {
      if (!(await confirmAction({ title: 'Regenerate recovery codes', body: 'Your current recovery codes stop working.', ok: 'Regenerate', danger: false }))) return;
      try {
        this.recoveryCodes = (await api.post('/-/profile/recovery_codes')).recovery_codes;
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    downloadCodes() {
      download(`gitrs-recovery-codes-${session.user.username}.txt`, `${this.recoveryCodes.join('\n')}\n`);
    },
    async addPasskey() {
      this.pkBusy = true;
      this.error = '';
      try {
        const start = await api.post('/-/profile/passkeys/start', { name: this.passkeyName.trim() });
        const cred = await navigator.credentials.create({ publicKey: creationOptions(start.publicKey) });
        await api.post('/-/profile/passkeys/finish', { credential: credentialToJSON(cred) });
        this.passkeyName = '';
        this.showPasskeyForm = false;
        this.notice = 'Passkey added.';
        await this.load();
      } catch (e) {
        this.error = e.name === 'NotAllowedError' ? 'The passkey request was cancelled or timed out.' : e.message;
      } finally {
        this.pkBusy = false;
      }
    },
    async removePasskey(k) {
      if (!(await confirmAction({ title: 'Delete passkey', body: `Delete passkey "${k.name}"?`, ok: 'Delete' }))) return;
      try {
        await api.del(`/-/profile/passkeys/${k.id}`);
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async link(p) {
      try {
        const { url } = await api.post(`/-/auth/oidc/${encodeURIComponent(p.name)}/link`, { redirect: '/-/user_settings/security' });
        window.location.assign(url);
      } catch (e) {
        this.error = e.message;
      }
    },
    async unlink(i) {
      if (!(await confirmAction({ title: 'Disconnect account', body: `Disconnect ${this.providerLabel(i.provider)}? You will no longer be able to sign in with it.`, ok: 'Disconnect' }))) return;
      try {
        await api.del(`/-/profile/oidc/${i.id}`);
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>

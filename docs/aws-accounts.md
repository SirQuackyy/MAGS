# MAGS account preview

Use **Settings → MAGS account** in the desktop app or the welcome screen in Companion. Choose **Create account**, verify your email, and set up an authenticator in the secure browser. Use the same account on each device. Existing paired workspaces remain in their earlier service and retain the earlier credentials. No profiles or secrets are imported automatically.

[Open the account portal](https://5nwp0td4pi.execute-api.us-east-1.amazonaws.com/login) to review devices, revoke sessions, configure encrypted provider keys, connect GitHub, create a private project repository or view jobs. A desktop browser login is a separate session from the native desktop grant. The desktop app can resume its own session from the OS credential store. On iPhone the account page also provides direct provider key entry. A stale save requires reviewing the latest change before retrying.

## Connect GitHub

Make sure you choose the intended GitHub identity. The first link stays bound to your MAGS account even after you disconnect. After signing in to MAGS, choose **Sign in to GitHub** in the account portal. Use your own personal GitHub account and grant MAGS Studio Workspaces access to your project repositories. If GitHub asks you to install the app, select your personal account. Return to MAGS and choose **Check connection**. Your GitHub user ID is bound to one MAGS account. You can reconnect the same user after disconnecting.

The Multi-Agent-Game-Studio organization owns the sign-in app. Each project creates a private repository under your GitHub username. MAGS needs repository administration to create it and contents access to read and save files. Review GitHub’s installation scope carefully. You can manage access in GitHub Settings under Applications. Removing access prevents subsequent repository operations and new jobs. Job inputs, results and sync records stay in your MAGS account on AWS.

## Choose your models

Under **Models for new jobs**, save one OpenAI API model for cloud jobs and one Codex model for local jobs. Desktop accepts exact model IDs. Companion and the portal offer suggestions and a custom ID field. Choose a model supported by the credentials you use in that mode. The cloud starting value is `gpt-5.4-mini`. Use `default` locally to let the signed-in Codex CLI choose its default. The local setting runs Codex on the desktop and can still call OpenAI.

Changes apply to new jobs across this account’s projects. Save each field separately. If another device saves first, refresh and review its value before trying again. The job review shows the saved model. Existing jobs keep their submitted choices. Model access and pricing depend on your provider account. An unavailable model fails without switching providers.

## Preview limits

The account preview has its own project list. Full editor workspaces, legacy Git synchronization and push notifications have not been moved. The OpenAI API option bills the account's own key. The hosted subscription choice is disabled pending integration eligibility. The infrastructure repository contains the optional local Codex terminal helper. No provider mode silently falls back to a shared credential.

## Migration build 67.1

This package carries the account screens on the combined build 67 desktop, helper and Companion baseline. Existing editor ownership, recovery, approval checks and notification transport remain in place. Use **Open jobs** in the account portal to inspect imported results and expand **Imported Studio history** to see the state of prior runs at the time of each copy. A running status there describes the original service. It does not launch another worker.

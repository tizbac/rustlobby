# AGENTS.md

Repository-specific instructions for agents working on RustLobby.

## Testing credentials

- **Never use the user's saved accounts or saved credentials for testing.**
  Always create a disposable test account (for example in a throwaway local
  uberserver database) or use explicit environment variables such as
  `UBERSERVER_USER` / `UBERSERVER_PASS` that point at that test account.
- Do not read, print, or reuse passwords stored in the system keyring or in
  `~/.config/rustlobby/settings.json` for automated or manual tests.
- Credentials saved by the app ("Save credentials") go to the system keyring
  via the `keyring` crate; passwords must never be written into the settings
  JSON file or committed to the repository.

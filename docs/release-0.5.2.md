**Ferrite 0.5.2 Home** is a stable update for x86_64 and ARM64.

Open **Osmium → Updates**, check for updates, download and restart. In a terminal, run `ferrite update`, save your work and run `ferrite restart`.

### What's changed

- System updates can ship independently of installer builds. Ferrite applications have separate image layers so unchanged layers can be reused. This first transition may still be a large download.
- Osmium and `dnf install` share background Fedora metadata refreshes on unmetered connections. Package installation stays atomic.
- Starting with 0.5.2, Ferrite gives pending app changes or a rollback priority over a downloaded update. A second restart may be needed.
- Use `ferrite packages --previous` to compare package requests with the previous deployment. Confirm missing packages with `rpm -q NAME` and reinstall wanted packages with `ferrite install NAME`. Previously missing apps are not restored automatically.

This release has no new ISO. For a fresh installation use the [0.5.1 installer](https://github.com/Ferrite-Linux/ferrite/releases/tag/v0.5.1), then update normally.

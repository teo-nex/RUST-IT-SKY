# Reporting a security issue

Do not post secrets, sensitive inputs or raw receipts in a public issue. Use the repository’s **Security → Report a vulnerability** option if available. Otherwise ask the maintainer for a private contact channel without including technical details.

Include the version, platform, a minimal synthetic example and the boundary you expected the tool to enforce. Avoid sending actual credentials or a customer repository.

## Trust boundaries

- Treat the MCP client and its local file access as trusted. Review the manifest before allowing a live run. Selected source files, public tests, contracts and dependencies can reach the configured model provider.
- Local holdout tests are excluded from the model request. Their values may appear in local failure diagnostics. Keep state folders out of published archives.
- Reviewed Rust code is still required before adopting a candidate. Local checks use macOS sandbox-exec. A passed test suite only covers the cases you provided.
- Budget zero permits local translation and existing receipt checks. It authorizes no new delegations. Installing the tool and building a project are separate actions.

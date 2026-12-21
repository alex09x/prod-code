# MCP directory metadata

The MCP server runs locally. Install the [native client](../distribution.md),
[connect a worker](../agent-setup.md) and start `prod-code mcp` in the checkout.
A worker address speaks the prod-code protocol. Do not advertise it as an
HTTP endpoint for MCP clients.

The [registry descriptor](../../server.json) uses the official
[custom installation path](https://github.com/modelcontextprotocol/registry/blob/main/docs/reference/server-json/official-registry-requirements.md#installation-or-connection-information).
Its version tracks the published client. Review it against the current release
before submitting. The six native downloads are standalone binaries.

The [Glama draft](glama.json) stays here because
[placing it at the repository root claims ownership](https://glama.ai/blog/2025-07-08-what-is-glamajson).
Move it only after the maintainer approves that action.

[Smithery](https://www.smithery.ai/future) retired its proxy, CLI and SDKs.
We have no hosted MCP URL or supported Smithery deployment to describe.
A legacy `smithery.yaml` would suggest an installation route we do not ship.

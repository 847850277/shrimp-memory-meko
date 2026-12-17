# Public demo and private capture

## Data boundaries

| Traffic | Destination | Access and effect |
|---|---|---|
| `GET` or `HEAD` on `/meko/`, `/meko/ui` and the Harbor Checkout tree and source paths | `showcase` on loopback port 7881 | One reviewed snapshot. No API keys, provider calls or private reads. |
| `POST /meko/api/v1/prompt-runs` | `serve` on loopback port 7882 | A private Bearer token writes daily turns to a dedicated private pack. A separate demo token can write only the reserved synthetic project. |
| Private recall | Agent → native Meko MCP | Use the authenticated account, dedicated pack ID and exact project. Resolve evidence under the original writer. |
| Public refresh | Operator export | Review the demo pack, cards and source turns before replacing the snapshot. Promotion inside Meko never changes the public site. |

Use separate service accounts or containers and separate mounts. Never route public reads to the worker, even for requests that carry a token. Restrict access to the private Meko pack itself. Projects inside one pack are namespaces for one trusted owner, with no independent account-level permissions. Use distinct packs and appropriate membership for different trust boundaries.

## Authenticated worker

Create two dedicated datapacks. Keep the account default out of both paths. Store credentials outside the repository in an owner-only environment file, mode 600. The following shows the shape of `live.env`. Replace every placeholder. Generate two independent random 32-byte tokens, for example using Python's `secrets.token_hex(32)` in a provisioning script that writes directly to the protected file.

```text
SHRIMP_LISTEN=127.0.0.1:7882
MEKO_MCP_URL=https://mcp.mekodata.ai/mcp
MEKO_API_KEY=<server key>
MEKO_DATAPACK_ID=<private pack ID>
MEKO_PROJECT_DATAPACKS={"harbor-checkout":"<dedicated demo pack ID>"}
INGEST_TOKEN=<private token>
MEKO_DEMO_PROJECT=harbor-checkout
DEMO_INGEST_TOKEN=<separate demo token>
MEKO_AUTO_PROMOTE_PROJECTS=["harbor-checkout"]
LLM_BACKEND=vertex
LLM_URL=<full HTTPS chat completions endpoint>
LLM_API_KEY=<provider key>
LLM_MODEL=<model ID>
LLM_RPM=6
WORKER_INTERVAL_SECONDS=1800
```

Run a single `shrimp-memory-meko-server serve` with this environment. For Docker use `--env-file` and a separate read-only binary mount. Do not shell-source JSON configuration. Use a writable private tmpfs for the worker lock. Allow only the collector to read its environment. The snapshot needs neither this file nor the operator's maintenance environment.

Configure [meko-bin](../README.md#stop-hooks) with the base URL including `/meko`, the private token, an isolated outbox and the private pack ID. Only the server maps projects to packs. For a synthetic demonstration use a separate client file, demo token, demo pack ID, fixed `SHRIMP_PROJECT=harbor-checkout` and a different spool. Never attach this demo file to an everyday Stop hook. A private token cannot write the reserved name. A demo token cannot write another project or read collector APIs. The collector rejects unpaired scopes, reused tokens and shared demo pack mappings at startup.

A successful POST returns HTTP 200 with the run, message, conversation and writer IDs. The worker wakes immediately. When Meko has accepted a turn but the conversation is still absent from listings, it retries that project with backoff. A periodic full scan recovers after a restart. Check for a complete card, topic index and source before declaring recall ready. The default promotion allowlist is empty. Allowlist only controlled synthetic projects. The worker promotes an independent copy of a classified revision. Ordinary private projects stay in the working collection.

## Publish the public snapshot

1. Build the release binary and follow the [handoff guide](hackathon-demo.md). Verify each working card and its linked requests and responses. Publication is a one-way change to the shared collection.
2. Stop the private worker before running maintenance commands. Publish each reviewed revision and export to a new file. Do not use a working directory that could be archived. The file contains evidence text even though device metadata is removed.
3. Review the exported JSON and scan it for credentials and personal information. Copy only the release binary and the reviewed snapshot to a dedicated read-only mount. Keep secrets outside that mount. Use a separate, credential-free account or container.
4. Start the public process with an unused loopback port. The example runs on a Linux host or in a host-network container. No port publication is needed.

```bash
env -i /demo/server showcase /demo/demo.json --listen 127.0.0.1:7881
curl --fail http://127.0.0.1:7881/health
```

For a container, use an unprivileged UID, `--read-only`, `--cap-drop ALL`, `--security-opt no-new-privileges` and a read-only mount. Never mount the directory containing the private configuration. The snapshot process does not initialize an LLM, MCP session or ingestion route. Refresh by reviewing and deploying another complete snapshot. Keep the previous snapshot for rollback.

## Nginx

Check the entire effective configuration for collisions. Record existing response codes first. Back up the configuration before editing it. Add only the following locations inside the intended HTTPS virtual host. The final slash in `proxy_pass` removes the mount prefix. Adjust the allowlisted project and prefix together if they change.

```nginx
        # Private ingestion only. No proxy to the worker's read or management routes.
        location = /meko/api/v1/prompt-runs {
            if ($request_method != POST) { return 405; }
            if ($args != "") { return 400; }
            client_max_body_size 2m;
            proxy_pass http://127.0.0.1:7882/api/v1/prompt-runs;
            proxy_http_version 1.1;
            proxy_set_header Host $host;
            proxy_set_header Authorization $http_authorization;
            proxy_set_header Cookie "";
            proxy_set_header Connection "";
            proxy_connect_timeout 3s;
            proxy_read_timeout 90s;
            add_header Cache-Control "no-store" always;
        }

        # BEGIN shrimp-memory-meko (reviewed read-only snapshot)
        location = /meko { return 308 /meko/; }
        location ^~ /meko/ {
            if ($request_method !~ ^(GET|HEAD)$) { return 405; }
            if ($uri !~ "^/meko/(?:ui/?|api/v1/projects(?:/harbor-checkout/(?:tree|runs/[0-9a-f]{32}))?)?$") { return 404; }
            proxy_pass http://127.0.0.1:7881/;
            proxy_http_version 1.1;
            proxy_set_header Host $host;
            proxy_set_header Authorization "";
            proxy_set_header Cookie "";
            proxy_set_header Connection "";
            proxy_connect_timeout 3s;
            proxy_read_timeout 10s;
            add_header Referrer-Policy "no-referrer" always;
        }
        # END shrimp-memory-meko
```

Run `nginx -t` before `nginx -s reload`. On a failed test, restore the saved configuration and retest it. After a successful reload compare all pre-existing routes with the baseline. Check both UI URLs, the topic tree, each linked run and a denied POST. For rollback, remove only this block or restore the exact backup if there have been no intervening edits. Validate again before reloading. Leave other workloads and their volumes untouched.


## Verify isolation

```bash
base=https://myapi.zhengpengde.vip/meko
curl -fsS "$base/api/v1/projects"
curl -sS -o /dev/null -w '%{http_code}\n' -X POST "$base/api/v1/prompt-runs"
curl -sS -o /dev/null -w '%{http_code}\n' -X POST "$base/"
```

The listing must contain only `harbor-checkout` in snapshot mode. Expect 401 for missing or incorrect ingestion credentials, 403 for a valid credential with the wrong scope and 405 for a POST to the UI. Verify the private project tree and every test run ID return 404. Compare the public topic list and **all** linked evidence against the approved export. Keep model traces, local receipts, private pack IDs and raw check output out of submitted materials.

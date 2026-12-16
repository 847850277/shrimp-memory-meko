# Read-only deployment

Use an isolated demo datapack and synthetic conversations. Keep the private collector on loopback. Never expose its token, environment, management commands or raw provider responses to a public reverse proxy.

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

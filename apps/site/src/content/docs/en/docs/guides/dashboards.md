---
title: "Omochi Dashboard"
description: "Open Omochi Dashboard, publish a service and manage boards"
sidebar:
  order: 2
---

Omochi Dashboard brings A2UI surfaces from running services into boards. The Hub manages boards, sharing and connections. A Gateway on the service provider's machine connects its local services to authorized Hubs.

## Open the Web app and connect a service

1. **Dashboard owner:** On the computer where you want to keep boards, run `npx @omochi-ui/cli hub` and open **http://127.0.0.1:5555/**. The CLI includes the Web UI and starts a local Gateway. For platform requirements and other distributions, see [installation](../../start/installation/).
2. **Service provider:** For a first run on the same computer, use a second terminal as the same OS user. With Node.js 22+ installed, publish a button that reports the installed Node.js version:

   ```sh
   npx @omochi-ui/utils button --service-id version-check --name "Node version" -- node --version
   ```

3. **Dashboard owner:** Create a dashboard, choose **Add view**, select the button's surface and save the board. Press **Run**. The Action reaches the utility, which runs the command and sends its version output back to the same view.
4. Stop the utility with Ctrl+C. The saved board marks the view unavailable. Run the same command again to reconnect the view with the same service ID.

For services on another computer, the provider installs the CLI there and starts `omochi-ui gateway --remote --pair` alongside the services. The Dashboard owner registers their Hub using the invitation. Keep both sides running. Follow [remote connections](../remote/) for pairing and revocation.

## Open an existing board

Recipients can open a shared board in a browser with the permissions granted by its owner. To view it in the **Omochi Flutter app**, paste the share link in **Hub connections**. To view individual service surfaces, register the app’s embedded Hub with their Gateway. See the [native client guide](../mobile/).

Existing installations keep the same CLI commands, Hub storage and client connections. Start the Hub with its existing configuration directory to reuse boards, identities and grants.

## Develop or embed a single surface

- Preview an SDK program that speaks stdio with the [development preview](../../reference/cli/#dev).
- Connect an SDK to a renderer directly with the [browser-local and WebSocket example](https://github.com/omochi-ui/omochi/tree/main/examples/direct-renderer). Press **Increment** to return an Action and see the updated count. Both modes work without starting a Hub or Gateway.
- Install the [Webhook](https://github.com/omochi-ui/omochi/tree/main/exporters/webhook) or [PyTorch](https://github.com/omochi-ui/omochi/tree/main/exporters/pytorch) Exporter on the producer's machine. Each guide specifies its A2UI version, catalog, surfaces and standalone connection.

## Start multiple processes together

Declare services and a layout in your project's `omochi.toml`, then start them together:

```sh
omochi-ui up --open
```

The initial layout is temporary. Choose **Save as dashboard** to keep an editable copy. Ctrl+C stops the processes started by this command. See the [CLI reference](../../reference/cli/#up) for a configuration example.

## Share a saved dashboard

```sh
omochi-ui hub --remote
```

Save a board and open **Share dashboard**. App interaction and layout editing can be allowed independently; both are disabled by default. Send the resulting link to recipients. Anyone holding it, including forwarded copies, receives the same permissions.

Keep the Hub and source apps running while recipients use the board. Shares follow the saved board, including views added or removed by the owner. Recipients can access the complete state and published images of the permitted Surfaces. Deleting the board ends its shares.

Layout editing permits changes to names, titles, positions, and sizes. Adding or removing views, changing sources, deleting boards, and managing shares require owner access. Allowing app interaction may change the source app's data.

To change permissions, revoke and reissue the link. **Revoke access…** ends access for everyone holding that link. Removing a local connection record does not revoke permission, and delivered data or completed actions cannot be recalled. See [troubleshooting](../../understand/troubleshooting/#revocation-reports-an-error) if revocation reports an error.

Use an [owner connection](../remote/#connect-from-a-hosted-browser) for full management. The [mobile and desktop app](../mobile/) can also open sharing links.

## Switch and save connections

The sidebar's **Connections** lists owner connections and shared dashboards.
Select a connection, then choose one of its dashboards below. Switching back
restores your previous dashboard. Shared access stays separate from owner access;
choose an owner connection in the list to manage the Hub.

Open a connection's **…** control to rename it, inspect its IDs, or remove its
saved entry. The header places **Remember connection**, **Open in app** and
**Disconnect** beside the current connection's name. **Remember connection** keeps the link and its access secret
in this browser so it can be opened after closing the tab. Without saving,
opened shares remain available only in the current tab. Saving does not increase
permissions, and removing a saved connection does not revoke Hub access. The
button changes to **Remembered** after saving, then disappears after five seconds
or when you switch connections. The connection stays saved; returning to it or
reloading does not show the confirmation again. Remember and app handoff are
available when connected through a public sharing link.

On narrow screens, **Switch connection** opens the connection list. Choose
**Disconnect** in the header to make the browser identity available to another tab. Close or finish
an owner invitation before disconnecting. Export, Board view and Delete are in
**More actions**; deleting a dashboard still requires confirmation.
When disconnected, choose a connection from the centered list. **Connection details** below it contains the browser ID and its reset action.

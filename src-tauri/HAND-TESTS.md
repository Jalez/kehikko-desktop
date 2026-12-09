# Hand tests for the app

Checks that need the running app on a Mac and a person looking at it. The unit
tests (`cargo test`) cover the argument checks and the permission files; these
cover what only WebKit and a screen can show.

## The feedback screenshot (`capture_available`, `capture_region`)

Needs a host whose feedback dialog has the "Screenshot of the module" box
(`src/host/shellCapture.ts` in Jalez/kehikko) and an app built from this branch.

1. Open Kehikot with a project that has at least one module on a kehikko.
2. On a module's container, open its header's Help menu and choose Feedback.
3. The dialog shows two unticked boxes. "Screenshot of the module" is enabled:
   no "Not available" sentence under it.
   - If it says "Not available in this version of the Kehikot app", the app is
     older than this branch, or the host is on a port the app did not start it
     on.
4. Tick "Screenshot of the module". The dialog steps aside for a moment and
   comes back with a picture.
5. The picture is that container and nothing else: its header and the module's
   own page inside it, sharp (not blurry on a Retina screen), not shifted up,
   down or sideways, and not the dialog itself. Content from the module's frame
   is in it (it is another site's page; this is the part a browser cannot do).
6. Move the canvas so the container runs past the right or bottom edge of the
   window, open Feedback again and tick the box. The dialog says the picture
   could not be taken because the region runs past the edge of the window.
   Bring it fully into view and it works again.
7. Zoom the page if the app allows it (View menu or Cmd +), tick again: the
   picture is still exactly the container.
8. No Screen Recording prompt appeared at any point, and System Settings >
   Privacy & Security > Screen Recording does not list Kehikot.
9. Nothing was written: the picture is only in the dialog (and, after Send, on
   the clipboard and in Downloads, which the host's page does). The app's log
   (`~/Library/Logs/Kehikot/` or the terminal it ran from) has no base64 text.

What a module can NOT do is not checkable by hand from the dialog; it is held by
Tauri refusing any origin but the host's (`capabilities/capture.json`) and by
`caller_allowed` in `src/capture.rs`, both unit-tested.

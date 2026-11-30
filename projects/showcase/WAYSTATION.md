# Waystation

Waystation is a short third-person exploration game. Follow the amber markers out of the shelter, climb the ridge, and activate the relay. The relay saves a recovery point and plays the Relay Overlook shot.

Open `projects/showcase/waystation.project.json` in Zeph3D. The project shares the Showcase robot, sky, beacon, and font through their existing asset IDs.

| Action | Keyboard | Windows controller |
| --- | --- | --- |
| Move | WASD or arrow keys | Left stick or D-pad |
| Jump | Space | Right bumper |
| Activate relay | E | Y |
| Recover | R | X |
| Pause or back | Escape | B |
| Navigate menus | Arrow keys | D-pad |
| Select | Enter | A |

Right-drag to orbit the camera and scroll to zoom. Select **Ridge Survey Drone** in the editor or press Tab in the standalone to try the baked ridge navigation. Select the drone and right-click the ground across the divider to issue a route.

## Editing

The viewport camera picker opens **Relay Overlook** at its saved pose and lens. In **Camera settings**, use **Update pose** to replace the shot view. To try the eased reveal, set **Ease back** to **48 ticks**, enable **Face checkpoint**, and choose **Apply shot settings**. The scout turns toward the relay when it is activated. Press the Interact button again during the hold to begin the return early. A return of zero ticks cuts straight back to the follow camera.

Edit `source/waystation/relay.gltf` under Showcase and select it in **Assets**. **Reimport changed dependents** keeps the relay mesh ID and the placed prefab overrides. Save scene edits and reopen the project to load the updated asset.

## Offline Windows export

With the project's Rust dependencies cached, build the tools and package to a new directory.

```powershell
cargo build --locked --offline --release --all-features -p zeph-editor -p zeph-player -p zeph-cook -p zeph-pack
target/release/zeph-pack.exe --nvidia omit target/release/zeph-player.exe projects/showcase/waystation.project.json target/waystation
target/waystation/zeph-player.exe --check-project
```

To package from the editor, use **File → Export project…** and choose **Checked** with NVIDIA **Omit**.

Open the exported `zeph-player.exe` to play. For a licensed NVIDIA build, enable NVIDIA features for this title in **Project Settings**, run **Set up NVIDIA DLSS**, and use the Direct3D 12 (wgpu) Play option. Use **Include if available** or **Require inclusion** when exporting from a verified setup. The Display and Graphics menu shows the requested and active choices.

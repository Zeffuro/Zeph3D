# Runtime UI

Build title screens, pause menus and HUDs inside a scene. Layout and action bindings use the same document in authoring preview, Play and the standalone player.

[Documentation](README.md) · [Zeph3D](../README.md)

## Build a title screen

1. Create a title scene and a gameplay scene. Open the title scene and select **UI Design → Title Screen**. In **Start target (optional)**, pick your gameplay scene. Select **Create & Attach** to create the `title`, `credits`, and Settings pages. Start loads the chosen scene, and Quit exits the game.
2. Select the title text in **Hierarchy** or on the canvas and edit **Text** in **Inspector**. Switch the canvas page to `credits` to replace the sample credit. Both pages use shared text styles and fit a 960 × 600 reference. The scene remains visible behind the menu.
3. Select a button to edit its **Action**. Add widgets with **Add UI** or the Hierarchy context menu. Any named page can open Settings, and Apply or Back returns to the opening page. Use **UI Document** to change the startup page or scaling. Use **Scene Settings → Set as default scene** if another scene launches first.
4. Try both a wide and portrait canvas using **Test UI**. Open Credits, go Back, preview a UI scale change in Settings, then use Back or Apply and return. Select Start to enter gameplay. Stop testing, save, and use **Project → Export project… → Checked** to build a standalone copy.

Choose **Blank** when you want to start with an empty page and name it yourself.

## Add a shortcut to a menu button

1. Open **Project → Input Map**, add a named action and give it a **Menu** binding.
2. In the Runtime UI editor, select a button on a page that captures menu input. Under **Behavior → Menu shortcut**, choose the named action.
3. Save, then open that page in Play and press the binding. The button receives focus and runs its existing action. You can change the physical binding in Input Map without changing the button.

Shortcuts use player 1 input and fire once per press. The button must be visible and enabled on the active page. If several eligible buttons match a press, the first in layout order activates. Text editing takes priority while a field is active.

You can also bind **Tap** or a directional drag in the **Menu** context. Start the gesture on empty menu space. It fires once when you lift your finger. A touch that starts on a button, scroll area, or text field controls that widget.

## Scale a HUD or menu for different screens

1. Set the canvas to your design size, such as 1920 × 1080. Open **UI Document** and set **UI scaling → Fit to reference**. Zeph uses the current canvas size as the reference. You can edit the dimensions or select **Use canvas size** later.
2. Try the portrait, ultrawide and 4K canvas presets. Widget sizes, text and spacing scale uniformly by the smaller width or height ratio. Anchors still use the full available safe area, so a HUD pinned to the screen edge follows that edge as the aspect ratio changes.
3. Use **Test UI** to check input at the preview size. The preview takes keyboard focus when it opens, so you can use the arrow keys and Enter right away. Editor Play scales to its game view resolution, and exported games scale to the player's output resolution. The player's **UI Scale** multiplies the fit, up to the layout limit of 16×. Choose **Window DPI** to size the interface using the display's DPI and the player's scale preference.

Scroll over the UI canvas to zoom around the pointer. Drag with the middle mouse button to pan, and choose **Fit** to see the whole canvas again. You can select, move and resize widgets while zoomed in. Zoom and pan affect the design view only.

Select a widget and use **Search properties** in Inspector to find a layout control. Try **anchor offset**, or **columns** on a Grid. Search **layout** to show the whole Layout section. Clear the search to return to your previous section layout.

For cards or inventory slots that should wrap when the screen narrows, give the panel a **Grid** child layout and set **Column sizing** to **Responsive**. **Minimum cell width** determines how many columns fit inside the panel's padding. **Shared gap** sets both spacings, and **Column gap** and **Row gap** can override each direction. Give the panel room to resize, then try the portrait and ultrawide presets. **Fixed** keeps an explicit column count.

For a settings row, add a **Row** in Hierarchy and set its **Horizontal anchor** to **Stretch**. Under **Use fixed size**, enter the row height and set the **Gap** between children. Add a **Unicode label**, give it a fixed width with **Horizontal anchor → Start**, and give it enough height if **Wrap text** is on. Set the control's **Horizontal anchor** to **Stretch** so it fills the space after the label and gap. **Stretch** uses the available width on that axis even if **Use fixed size** also has a width. Try the narrowest canvas with the longest translation, then use **Test UI** to try both the control and keyboard navigation.

## Add a custom full-screen page

1. In a **Third Person** project, press **F5** and try **Pause → Course Guide → Back to Pause**. Stop Play and open **Scene → Runtime UI editor**.
2. Choose `course-guide` and **UI Document** above the canvas. In **Inspector**, select **Duplicate page**, enter `controls` as the page ID, and choose **Duplicate**. The copy opens with its own widgets and focus links. Use **Add page** to start with an empty page.
3. Select a label and change its Text, then click outside the field. Switch the canvas to **Pause** and select the **Course Guide** button. Set **Action → Open controls**. The copy's **Back** action returns to the page that opened it.
4. Save, then open the page from Pause in Play. Use **Test UI** to check the same path at a different resolution. **Project → Export project…** includes the edited pages in a standalone build.

## Group settings in collapsible sections

1. In **UI Design**, select a Column and choose **Add UI → Collapsible Section**. You can also add a Section as a page root.
2. Set **Header text** and **Initially expanded** in **Inspector**. Use **Typography** to style the header. Under **Layout**, adjust the padding and gap around the children.
3. Select the Section and use **Add UI** to add controls or another Section. To move an existing widget into the Section, select it and choose the Section under **Parent**. UI Design shows the contents so you can select and edit them.
4. Switch between **Expand all sections** and **Initial section states** above the canvas. **Test UI** or Play lets you click individual headers or activate them with Enter or a controller. Closing a Section hides its contents, removes them from focus navigation, and frees their space. Use **Scrolling Column** for a long settings page and set its height to the visible area.

Set a height or minimum height on any existing Panel, Row, Column or Grid you move into a Section so the Section can reserve space for it. In **UI Design**, use the wheel over a scrolling panel or drag its scrollbar to reach and select offscreen controls. **Ctrl+wheel** zooms the canvas. Design scroll positions stay with the document and page during the editing session. **Test UI** starts with its own scroll position.

## Reuse a group of widgets

1. In **UI Design**, right-click a widget in **Hierarchy** and choose **Copy widget branch**. You can also select it and press **Ctrl+C**. The branch includes the selected widget and all its children.
2. Open the destination scene and page. Select a container and choose **Add UI → Paste widget branch**, or press **Ctrl+V**. A selected container receives the branch as a child. A selected control receives it as a sibling. Clear selection to paste at the page root.
3. Use **Duplicate widget branch** from a widget’s context menu to make an editable copy alongside it. Paste and Duplicate each take one Undo.

Copies keep their layout, appearance, and navigation within the group. Links to widgets outside the branch use automatic navigation in the copy. Buttons that open a named page require that page in the destination. Configure scene-local bindings in the destination scene. When a matching named text style exists, widgets share it. Otherwise they use the copied typography values locally.

## Share a linked UI component

1. In **UI Design**, right-click a widget in **Hierarchy** and choose **Create linked component…**. Enter a component name. That widget and its children become the source.
2. Open a destination scene and page. Use **Add UI → Insert linked component** and pick a component. You can place it under a container or at the page root.
3. Edit the source to update every instance. Select a linked widget to change its **Local overrides** for text, size, and offset. **Actions → Reset local overrides** returns that widget to the source values. **Make branch independent** keeps the current widgets as an editable copy.

Keep linked components outside other linked components and their source branches. If a source edit would break a destination page, binding, or local override, the editor keeps the previous version in every scene and reports the affected component. Reset an affected override or make the instance independent before removing its source widget.

## Show an inventory or quest list

1. Add an **Item list** variable in **Project Settings → Game Variables**. Use **Edit items** to enter an ID and label for each item. Add a Text variable named `selected-item` if gameplay needs to read the selection.
2. In **UI Design**, open a named page and use **Add UI → Item list**. In Inspector, set **Items variable** to the list and **Selected ID** to `game/selected-item`. Choose how many rows fit the container.
3. Use **Test UI**. Scroll with the wheel or drag the rows. Click the scrollbar track to jump, or drag its thumb. Navigate with Up and Down, and activate with Enter or the controller's confirm action. Selecting a row writes its ID into the Text variable. Changing a record's label keeps its identity and selection.

Use **Typography** in the Item List Inspector to style the row captions. Lists can share a named text style with labels and buttons. Fewer visible rows leave more of the UI drawing budget available for outlines, shadows, and other widgets.

Choose a texture next to a record in **Edit items**, then turn on **Show item icons** in the Item List Inspector. Plain rows keep the same label alignment. Clicking the image selects the same record as clicking its label. Item icon textures share a 32 MiB budget for decoded textures. Reusing the same texture across records uses that budget once.

Use project-wide values when the UI is shared across scenes. Only the configured visible rows are drawn, including for large lists. An empty list draws no rows. If a selected item disappears, the highlight clears and the Text variable keeps the last selected ID until another selection or script update. [Editing lists from scripts](gameplay.md#keep-an-inventory-or-quest-list) shows how to replace the records during Play.

To filter an Item List, add a Text variable and choose it under **Item list → Filter variable**. Set it with a [gameplay button action](#make-a-button-change-a-gameplay-variable) or write to the same Text variable from a script. The list shows labels that contain the query, ignoring letter case and spaces around the query. An empty query shows all items. If the selected item is hidden by the filter, its highlight returns when it becomes visible. Its ID stays in **Selected ID** until a new item is chosen or gameplay updates the value.

## Control a widget from a script

Set **Inspector → Scripting → Script name** to expose a widget's visibility and enabled flags to Luau or Rust. [Control a named UI widget](gameplay.md#control-a-named-ui-widget)

## Wire a button action

1. Give the target widget a **Script name**. A panel can start **Hidden** if it should appear only after the player opens it.
2. Select a button and open **Inspector → Behavior → Action**. Browse **Widget operations** or type an operation such as `Toggle visibility` to find it. Choose the operation, then search for the target widget by its Script name. **Toggle visibility** works for an inventory drawer. **Disable** works for a button the player should no longer be able to activate.
3. Use **Test UI** to try the button. Widget operations take effect immediately, including on pause pages.

Choose **Emit UI signal** to connect the button to a gameplay script. Enter a name such as `confirm-deploy`. Mouse, keyboard, and controller activation use the same action. [Handle a UI signal](gameplay.md#handle-a-ui-signal)

Choose **Action list** to run up to eight widget operations, gameplay variable actions, or UI signals from one click. Use **Add action** to build the list and **Move up** or **Move down** to set the order. For example, show an inventory panel, update a gameplay variable, then emit `inventory-opened`. Page and scene navigation have their own choices in the **Action** menu.

## Showcase examples

Open **Runtime UI Workshop** to try the HUD, pause menu, and settings. In Play or the standalone player, use **Pause** or **Escape** to open the menu, then choose **Settings**. Change **UI Scale** or toggle **Control Hints** to preview the HUD. Navigate with the arrows and Enter, a controller, or a pointer. **Apply** keeps the changes and **Cancel** restores the previous values. Standalone Apply saves per-user preferences. Use `--ui-settings PATH` to choose a separate file. Editor Play keeps preferences inside that Play session.

Open **Runtime UI Presets** to try the scrollable scale list. In **Pause → Settings**, scroll or drag the list, or use Up and Down to reveal a preset and Enter to preview it. Right moves focus to **Apply** and Left moves it to **Cancel**. The Runtime UI editor can change the presets and number of visible rows.

Open **Runtime UI Images** to compare **Cutout** and **Alpha Blend** on the same artwork. In **UI Design**, drop a PNG, JPEG or KTX2 from your file manager, or drag a cooked texture from **Assets**, into the canvas safe area to create and select an Image on the current page. To replace existing artwork, drag a texture from **Assets** onto **Inspector → Appearance → Texture**. On an empty Panel, drop the texture onto **Add image**. Undo removes the placement and keeps the imported texture. The standalone package includes the image and its authored settings.

Open **Runtime UI Scroll Panels** and choose **Pause → Settings**. Scroll the mixed-content panel with the wheel, drag its contents or scrollbar, or use Down to focus **Control Hints**. **Apply** and **Cancel** stay in place. In the Runtime UI editor, enable **Scroll vertically** on a panel with a Column layout.

Open **Runtime UI Text Entry** and choose **Pause → Settings**. Click the profile name field or press Enter to edit up to 64 printable ASCII characters. Use Shift with the arrow keys to select text, then choose **Apply** to save the name.

Open **Runtime UI Unicode Labels** to see shaped text, monochrome emoji fallback, and wrapping. The Runtime UI editor offers **Unicode label** and **Wrap text** in scenes configured with the shaped font atlas.

Open **Display and Graphics Exhibit**, pause, and choose **Settings** for a fullscreen example. Its [UI document](../projects/showcase/assets/ui/player-settings.json) defines the tabs, scrolling settings rows, focus links, details, and Apply bar. Use **Scene → Runtime UI editor** to preview or adjust the layout. With a shaped font atlas, set a button's style to `shaped` to use proportional text. The player supplies values, hardware availability, saving, and display-change confirmation through the settings actions bound to the widgets.

Open the Showcase **Title Screen** scene and select **Test UI** to start at **Signal Workshop**. The **Enter workshop** button loads Display and Graphics Exhibit. Use **Stop** to return to the title designer. Regular Play also follows scene actions. Record Play captures one scene at a time.

In **Inspector → Behavior → Action**, choose **Restart scene** to restart the scene currently running. A Pause menu shared by several scenes can use the same Restart button in each one. Choose a named destination under **Start a scene** when the button should always open a specific scene. If a button from an older project shows a named destination, select **Restart scene** to make it follow the running scene.

On an authored scene with no UI, **Scene → Runtime UI editor** offers **Blank**, **HUD Overlay**, **HUD with Controls**, and **Title Screen**. Choose a starter, optionally pick another scene for the Title Screen's Start button, and select **Create & Attach**. The editor previews the starter and installs its shaped font if needed. **HUD with Controls** adds a pause menu and a page for the standalone game's [input recorder](gameplay.md#let-players-record-a-binding).

In **Runtime UI Unicode Labels**, choose **Pause → Settings** to edit a Unicode profile name. The single-line field accepts up to 64 UTF-8 bytes and moves, selects, and deletes whole graphemes. In a scene with the shaped atlas, choose an imported face under **Inspector → Typography → Font** for the field. The field uses the bundled fonts for characters missing from that face. Characters absent from all available fonts appear as replacement glyphs and keep their original text on save. Use Ctrl+C, Ctrl+X, and Ctrl+V to copy, cut, and paste in Play or the standalone player. Use Command on macOS. Action replay records the resulting edits so playback works with any clipboard contents.

## Bind a HUD label to gameplay

1. In **Scene Settings → Gameplay variables**, add a scene variable and choose its type. For example, create the Integer `score` with initial value `0`, or the Text `objective` with initial value `Find the beacon`. For a value shared across scenes, declare it in **Project Settings → Game Variables** and select its `game/` name in the binding.
2. Open **Scene → Runtime UI editor**, select the **HUD** layer, and choose an ordinary label in the widget tree. Under **Gameplay variable**, choose the variable and enter an optional prefix. Choose **Apply binding**. A toggle displays `ON` or `OFF`.
3. Check the starting value in the canvas. Press **F5** to test updates from [gameplay scripts](gameplay.md#react-to-triggers-in-luau). Each scene chooses its own binding even when it shares its UI document with another scene.

To clear the binding, choose **Static text** and **Apply binding**. The label uses the Text field again. Save stores the scene binding and initial value, which the exported player uses when it starts.

## Build a health bar

1. In **Scene Settings → Gameplay variables**, add an Integer or Number named `health` with initial value `100`.
2. Open **UI Design**, choose the **HUD** layer, then select **Add UI → Progress Bar**. In **Inspector**, set **Value** to `health`, **Minimum** to `0`, and **Maximum** to `100`. Set the fill and track colors, direction, and layout.
3. Use **Design preview** to check how the bar looks when partly filled. Use **Test UI** or Play to see the current gameplay value. Values below the minimum show an empty bar. Values above the maximum show a full bar.
4. Bind an ordinary label to the same value to show a number alongside the fill. A button, trigger, or [gameplay script](gameplay.md#react-to-triggers-in-luau) can update the value. To share it across scenes, declare it in **Project Settings → Game Variables** and select `game/health`.

## Make a resizable image frame

1. Import a texture with artwork for the corners, edges, and center. In **UI Design**, select a Panel and drop the texture onto **Add image**, or select an Image widget and drop it onto **Texture**.
2. Set **Fit → Nine-slice** and enter the left, top, right, and bottom margins in source pixels. Leave at least one source pixel between opposing margins. The corners follow the UI scale, while the edges and center stretch to fit. At very small sizes, opposing corners shrink proportionally.
3. Turn off **Draw center** for an open frame. Use **Alpha Blend** for partial transparency. An image background on a Panel sits behind its children.
4. Change the canvas resolution or the widget's size to check the frame, then save. Export includes the texture with the UI document.

## Make a button change a gameplay variable

1. Define a variable under **Scene Settings → Gameplay variables** or **Project Settings → Game Variables**. Choose **Integer** for counts or **Number** for values with a fractional part.
2. Expand **Gameplay button actions**. Name an action, select its variable, and choose **Set**, **Add**, **Subtract**, **Multiply**, or **Divide**. Arithmetic is available for Integer and Number. Division requires a nonzero divisor. Integer division rounds toward zero.
3. In **UI Design**, select a button and pick your **Gameplay** action under **Action**. Several buttons can use the same action.

Play or use **Test UI** to try it. Activating the button immediately updates the value, including while a menu has paused simulation. A HUD label bound to the variable will show the result. A game variable keeps that value across scene changes until the run ends. If several scenes share the UI document, define the same action name in each scene.

## Update the HUD from gameplay

Bind a HUD label or Progress Bar to a gameplay variable. A [trigger connection](gameplay.md) can set the variable on enter, exit, or interact. Luau and project Rust scripts can also write it. Set the authored initial value so the HUD is correct before the first event.

To show or hide a widget, add a **Toggle** in Scene Settings or Project Settings. Select the widget in **UI Design → Hierarchy**, open **Gameplay visibility** in Inspector, and choose the Toggle and its visible value (**On** or **Off**). Scripts, button actions, and trigger connections can set the same Toggle. Bind a container to control its entire subtree. The binding is local to the scene and takes effect in **Test UI**, Play, and standalone. The widget's authored **Hidden** setting still applies.

Engine hosts in Rust can call `SceneRenderer::menu_mut` and use the menu's `set_hidden` or `set_disabled` by widget ID.

## Edit layout and focus

In **UI Design**, choose a widget in **Hierarchy** or the canvas to edit it in **Inspector**. The canvas previews text as you type. Press **Enter** on a single-line field or click away to apply one undoable edit. In multiline Text, **Enter** and **Shift+Enter** add a line. Click away or press **Ctrl+Enter** to apply. Sliders apply on release. Choose **UI Document** to see document and page settings. Use **Scene** in the top toolbar to return to 3D editing.

Drag a layer root or an Overlay child in the preview to set its anchor offset. An outline follows the drag, release commits one edit, and Escape cancels. Drag a sibling above or below another in the tree to change the order within a Row, Column or Grid. Choose a page and resolution above the canvas and a safe area in the UI document's **Inspector**. **Focus guides** shows the resolved navigation links. **Test UI** runs the menu from its startup page with those dimensions and insets. **File → Save** stores UI changes in the project manifest. Save As and export carry the edits without changing the source JSON asset.

## Choose a font

Select a label or button and open **Inspector → Typography**. **Ubuntu Light** gives you proportional Unicode text with an emoji fallback. **Pixel** uses the bitmap face. Newly added labels and buttons use Ubuntu Light when the document has the shaped font atlas. Add a **Unicode label** for multiline wrapping. UI starters install the bundled atlas automatically.

To use your own font, import a TTF or OTF from the **Assets** dock. In **UI Design**, select a label, Unicode label, or button and choose the imported face under **Font**. Missing characters fall back to the bundled fonts. **Font size** controls the height in UI pixels before UI scaling. **Reset** returns to the widget style's size. Separate weight and italic files can be imported as separate faces.

Use fonts you have permission to distribute with your game. Checked export includes each referenced cooked font. The importer supports single-face fonts with vector glyph outlines.

In **Window DPI** mode, the standalone player multiplies UI sizes by the player's **UI Scale** and the window's DPI scale. At the same DPI and UI Scale, a 24 px font keeps the same size in pixels when the resolution changes. **Fit to reference** scales typography with the layout. Use the canvas resolution presets to check layout and safe areas for the displays your game targets.

Open **Spacing and alignment** in the widget's Inspector to set alignment and letter spacing. Start follows the paragraph direction. Proportional text uses kerning by default. Turn it off to disable the font's pair adjustments. Letter spacing adds a gap between shaped character groups and affects wrapping. Unicode labels also let you add or subtract space between lines. Spacing values are UI pixels before UI scaling.

Open **Outline and shadow** on a label or button to add either effect. Set the outline width and color, or set the shadow color and X/Y offset. Positive Y moves the shadow down. Both use the widget's clip bounds, so give the text room for its outline or shadow.

## Share typography across pages

Style one label or button, then choose **Typography → Create style…** and name it. Choose that name in **Text style** on any compatible widget in the same UI document. In **Manage text styles**, edit the font, size, spacing or effects and choose **Apply to all linked widgets**. Save the project to include the style and its font in the exported game.

Choose **Make local** to keep a widget's current typography and edit it independently. Deleting a style leaves local copies on its linked widgets. An unset font size follows each widget's default size.

## Use a UI document in another scene

For a shared HUD, attach a UI document to a scene, then open **Project Settings → General → Default UI** and choose that scene. Authored entity scenes inherit the default automatically, including new scenes. Use **Scene Settings → Runtime UI** to give a title screen or other scene a local override, or choose **No UI** for a cutscene. Switching modes retains any local attachment so you can restore it later.

The default copies the selected attachment's startup page, font, and bindings when you set it. Its bindings use project variables such as `game/score`, whose values carry across scene changes. The UI document itself is shared, so editing its layout or styles updates every scene that uses it. Each scene creates its own widget instances when it starts.

To share a UI document between selected scenes, open **UI Design** or click **Attach UI…** in **Hierarchy**, choose **Use existing**, select the source scene, and click **Link document**. **UI Document**, above the canvas, shows the scenes using it. A local attachment can choose its own startup page and scene-specific bindings.

Linking takes the source scene's font and HUD label bindings. Provide compatible variables in the destination or bind to a shared `game/` variable. Configure **Gameplay visibility** in each scene that needs it. Save the project to include the link and startup page in export.

For a title screen, attach a document to the opening scene and use a **Start** action to enter gameplay. Link a shared HUD and pause menu to the gameplay scenes. Store cross-scene values such as health or currency under **Project Settings → Game Variables**. A scene change opens the destination's startup page and restores its starting focus.

Saving the project stores its UI design, attachments, and initial gameplay values. A new Play session or standalone game starts from those values. Add **Save slot** and **Load slot** actions to buttons on Pause or named pages to let the player explicitly save and restore selected game variables. Player preferences use separate storage. See [Save and load game variables](gameplay.md#save-and-load-game-variables).

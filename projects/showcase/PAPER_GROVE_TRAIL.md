# Paper Grove Trail

Guide the purple walker between the paper pines to the red flag. On the Projects screen choose **New project** (or **File → New Project…** from an open project). Select **Paper Grove Trail**, enter a name and folder for your copy, then choose **Create project**. You can also open the [original showcase project](paper-grove-trail.project.json).

Press **F5** to play. Use **WASD** to move. From the trailhead, hold **W** to follow the tan path. When the HUD says **Flag reached!**, click the game's **Pause → Restart** to return to the trailhead.

## Make the trail your own

Press **Shift+F5** to stop Play before editing.

1. In **Hierarchy → Pines**, select **Trailhead pine**. In **Inspector → Transform → Translation**, change **X** from **−2.70** to **−2.00**. The tree moves closer to the path. **Visual → Facing** is set to **Face camera upright**, so its trunk stays vertical as you orbit the view.
2. Select **Red flag goal** in the Hierarchy. Change **Translation Z** from **−3.55** to **−1.50**. The flag and its finish trigger belong to the same entity and move together.
3. Press **Ctrl+S**, then **F5**. Walk up the path again. The finish message should appear when you reach the flag at its new position.

The pine and rocks use Kenney's Nature Kit. The walker and flag use Kenney's New Platformer Pack. Both packs are CC0. [Nature Kit](https://kenney.nl/assets/nature-kit) · [New Platformer Pack](https://kenney.nl/assets/new-platformer-pack)

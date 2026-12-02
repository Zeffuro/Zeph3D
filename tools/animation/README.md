# Dance on Kenney Male C

Prepare two downloads with Python 3.8 or later. The script uses the standard library.

1. Download **Mini Characters 1.0** from Kenney. Keep the ZIP intact. [Kenney Mini Characters](https://kenney.nl/assets/mini-characters)
2. Download the free **Standard** edition of the Universal Animation Library. Keep the ZIP intact or extract its `Unreal-Godot/UAL1_Standard.glb`. Both publishers supply these assets under CC0. [Quaternius Universal Animation Library](https://quaternius.com/packs/universalanimationlibrary.html)
3. From the Zeph3D repository, run the command below. Substitute the paths of your downloads. The last argument is the output folder.

```sh
python tools/animation/prepare_kenney_clip.py "kenney_mini-characters.zip" "Universal Animation Library[Standard].zip" "Prepared"
```

In a 3D project, drag **Kenney Male C.glb** from the output folder into **Assets**, select the cooked animation and click **Add to scene**. Select the skinned visual in the Hierarchy. Under **Inspector → Visual → External animation clips**, enter the path to **Kenney Dance_Loop.glb** in **Clip source** and click **Add clips**. Open **Animation playback → Clip**, select **Dance_Loop**, choose **Apply playback**, and press **F5** for Play. Stop and save the project to keep that selection. A character using an Animation State Machine can select the new clip in a state.

The character keeps its original 32 animations and embedded palette. During the one-second dance, look for the torso leaning to alternating sides, with the head, arms and legs following. Kenney's arms and legs each have a single rigid segment. The preset transfers upper-arm, thigh, chest and head rotations through their rest poses and scales pelvis displacement by hip height. Elbows, knees, hands and feet cannot articulate independently. A foot can enter the floor by about 3 cm in this dance.

`--clip Walk_Loop` selects a different source clip. Dance is the visually checked example. Contact, seated poses and interactions with objects need individual review. This preset recognizes the specified Male C model and in-place Standard library. Other builds, character proportions, rest poses and root-motion exports need their own mapping.

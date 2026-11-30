pub mod catalog {
    #[link(wasm_import_module = "zeph_catalog_v1")]
    unsafe extern "C" {
        fn read_item(id: *const u8, len: u32, out: *mut u8, capacity: u32) -> i32;
        fn read_quest(id: *const u8, len: u32, out: *mut u8, capacity: u32) -> i32;
        fn read_quest_stage(
            id: *const u8,
            len: u32,
            index: u32,
            out: *mut u8,
            capacity: u32,
        ) -> i32;
        fn read_dialogue(id: *const u8, len: u32, out: *mut u8, capacity: u32) -> i32;
        fn read_dialogue_choice(
            id: *const u8,
            len: u32,
            index: u32,
            out: *mut u8,
            capacity: u32,
        ) -> i32;
    }

    pub const BUFFER_BYTES: usize = 776;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Item<'a> {
        pub name: &'a str,
        pub description: &'a str,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Quest<'a> {
        pub title: &'a str,
        pub objective: &'a str,
        pub required_item: Option<&'a str>,
        pub dialogue: Option<&'a str>,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct QuestStage<'a> {
        pub id: &'a str,
        pub objective: &'a str,
        pub signal: &'a str,
        pub required_item: Option<&'a str>,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Dialogue<'a> {
        pub speaker: &'a str,
        pub text: &'a str,
        pub next: Option<&'a str>,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct DialogueChoice<'a> {
        pub id: &'a str,
        pub label: &'a str,
        pub next: &'a str,
    }

    pub fn item<'a>(id: &str, buffer: &'a mut [u8]) -> Option<Item<'a>> {
        let [name, description] = read(read_item, id, buffer)?;
        Some(Item { name, description })
    }

    pub fn quest<'a>(id: &str, buffer: &'a mut [u8]) -> Option<Quest<'a>> {
        let [title, objective, required_item, dialogue] = read(read_quest, id, buffer)?;
        Some(Quest {
            title,
            objective,
            required_item: optional(required_item),
            dialogue: optional(dialogue),
        })
    }

    pub fn quest_stage<'a>(id: &str, index: u32, buffer: &'a mut [u8]) -> Option<QuestStage<'a>> {
        let [id, objective, signal, required_item] =
            read_fields(id, buffer, |ptr, len, out, capacity| unsafe {
                read_quest_stage(ptr, len, index, out, capacity)
            })?;
        Some(QuestStage {
            id,
            objective,
            signal,
            required_item: optional(required_item),
        })
    }

    pub fn dialogue<'a>(id: &str, buffer: &'a mut [u8]) -> Option<Dialogue<'a>> {
        let [speaker, text, next] = read(read_dialogue, id, buffer)?;
        Some(Dialogue {
            speaker,
            text,
            next: optional(next),
        })
    }

    pub fn dialogue_choice<'a>(
        id: &str,
        index: u32,
        buffer: &'a mut [u8],
    ) -> Option<DialogueChoice<'a>> {
        let [id, label, next] = read_fields(id, buffer, |ptr, len, out, capacity| unsafe {
            read_dialogue_choice(ptr, len, index, out, capacity)
        })?;
        Some(DialogueChoice { id, label, next })
    }

    fn optional(text: &str) -> Option<&str> {
        (!text.is_empty()).then_some(text)
    }

    fn read<'a, const N: usize>(
        import: unsafe extern "C" fn(*const u8, u32, *mut u8, u32) -> i32,
        id: &str,
        buffer: &'a mut [u8],
    ) -> Option<[&'a str; N]> {
        read_fields(id, buffer, |ptr, len, out, capacity| unsafe {
            import(ptr, len, out, capacity)
        })
    }

    fn read_fields<'a, const N: usize>(
        id: &str,
        buffer: &'a mut [u8],
        import: impl FnOnce(*const u8, u32, *mut u8, u32) -> i32,
    ) -> Option<[&'a str; N]> {
        let (&first, rest) = id.as_bytes().split_first()?;
        if id.len() > 64
            || !first.is_ascii_lowercase()
            || !rest.iter().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            })
        {
            return None;
        }
        let size = import(
            id.as_ptr(),
            id.len() as u32,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        );
        let mut row = buffer.get(..usize::try_from(size).ok()?)?;
        let mut fields = [""; N];
        for field in &mut fields {
            let (length, rest) = row.split_at_checked(2)?;
            let length = u16::from_le_bytes(length.try_into().ok()?);
            let (text, rest) = rest.split_at_checked(usize::from(length))?;
            *field = core::str::from_utf8(text).ok()?;
            row = rest;
        }
        row.is_empty().then_some(fields)
    }
}

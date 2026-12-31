fn grouped(s: &str) -> String {
    #[derive(Debug, Clone)]
    struct Group {
        key: char,
        words: Vec<String>,
    }
    impl Group {
        fn line(&self) -> String {
            format!("{}={}", self.key, tied(&self.words))
        }
    }
    enum Kind {
        Short,
        Long(usize),
    }
    fn tied(w: &[String]) -> String {
        w.join("/")
    }
    let mut groups: Vec<Group> = Vec::new();
    for w in s.split_whitespace() {
        let key = w.chars().next().unwrap_or('-');
        match groups.iter_mut().find(|g| g.key == key) {
            Some(g) => g.words.push(w.to_string()),
            None => groups.push(Group { key, words: vec![w.to_string()] }),
        }
    }
    let kind = if groups.len() < 2 { Kind::Short } else { Kind::Long(groups.len()) };
    let end = match kind {
        Kind::Short => "short".to_string(),
        Kind::Long(n) => format!("long {n}"),
    };
    format!("{} {end} {groups:?}", groups.iter().map(|g| g.line()).collect::<Vec<_>>().join(";"))
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    Ok(Output { out: grouped(&input.s), n: 0 })
}

//! 屬性值的隨機輸入：解析器不得 panic（NB3 回應不受我們控制，panic 會中止整份轉換）。

/// 固定種子的線性同餘產生器，免額外依賴、每次結果相同。
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn text(&mut self, alphabet: &[char], max_len: usize) -> String {
        let len = (self.next() as usize) % (max_len + 1);
        (0..len)
            .map(|_| alphabet[(self.next() as usize) % alphabet.len()])
            .collect()
    }
}

const ALPHABET: &[char] = &[
    '(', ')', ',', '.', '-', '+', 'e', 'E', ' ', '#', '%', '/', ';', ':', '0', '1', '9', 'a', 'f',
    'M', 'm', 'L', 'C', 'Q', 'A', 'a', 'Z', 'z', 'H', 'V', 's', 'r', 'g', 'b', 'u', 'l', 'é', '中',
    '\'', '"', '\\', '\n', '@', '{', '}', '*', '_',
];

fn svg_with(attr: &str, value: &str) -> String {
    let value = value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;");
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><g id="a"><path {attr}="{value}" d="M0 0L10 10Z" fill="#000"/></g><g id="b"><polygon points="{value}"/><text x="1" y="2" {attr}="{value}" style="font-size:{value}">t</text></g><style>.c{{{attr}:{value}}}</style></svg>"##
    )
}

#[test]
fn random_attribute_values_never_panic() {
    let mut rng = Lcg(0x5eed);
    for attr in [
        "transform",
        "fill",
        "stroke",
        "d",
        "opacity",
        "stroke-width",
        "font-weight",
        "letter-spacing",
        "font-family",
        "clip-path",
        "filter",
    ] {
        for _ in 0..400 {
            let value = rng.text(ALPHABET, 24);
            let svg = svg_with(attr, &value);
            let result = std::panic::catch_unwind(|| n2p_svgscene::parse(&svg));
            assert!(result.is_ok(), "{attr}={value:?} 讓解析器 panic");
        }
    }
}

#[test]
fn reviewer_probe_inputs_do_not_panic() {
    for (attr, value) in [("transform", "translate)10("), ("fill", "#aé123")] {
        let svg = svg_with(attr, value);
        assert!(
            std::panic::catch_unwind(|| n2p_svgscene::parse(&svg)).is_ok(),
            "{attr}={value:?}"
        );
    }
}

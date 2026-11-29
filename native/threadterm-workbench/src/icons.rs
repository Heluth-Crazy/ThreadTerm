//! Pierre 16-grid file icons shared by workbench surfaces.
pub mod optical;

use gpui_kit::{AnyElement, Image, ImageFormat, IntoElement, Styled, img, rgb};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

const FILE_NAMES: &[(&str, &str)] = &[
    (".babelrc", "babel"),
    (".babelrc.json", "babel"),
    (".bash_profile", "bash"),
    (".bashrc", "bash"),
    (".browserslistrc", "browserslist"),
    (".dockerignore", "docker"),
    (".eslintignore", "eslint"),
    (".eslintrc", "eslint"),
    (".eslintrc.cjs", "eslint"),
    (".eslintrc.js", "eslint"),
    (".eslintrc.json", "eslint"),
    (".eslintrc.yaml", "eslint"),
    (".eslintrc.yml", "eslint"),
    (".gitattributes", "git"),
    (".gitignore", "git"),
    (".gitkeep", "git"),
    (".gitmodules", "git"),
    (".oxlintrc.json", "oxc"),
    (".postcssrc", "postcss"),
    (".postcssrc.json", "postcss"),
    (".postcssrc.yaml", "postcss"),
    (".postcssrc.yml", "postcss"),
    (".prettierignore", "prettier"),
    (".prettierrc", "prettier"),
    (".prettierrc.cjs", "prettier"),
    (".prettierrc.js", "prettier"),
    (".prettierrc.json", "prettier"),
    (".prettierrc.mjs", "prettier"),
    (".prettierrc.toml", "prettier"),
    (".prettierrc.yaml", "prettier"),
    (".prettierrc.yml", "prettier"),
    (".stylelintignore", "stylelint"),
    (".stylelintrc", "stylelint"),
    (".stylelintrc.cjs", "stylelint"),
    (".stylelintrc.js", "stylelint"),
    (".stylelintrc.json", "stylelint"),
    (".stylelintrc.mjs", "stylelint"),
    (".stylelintrc.yaml", "stylelint"),
    (".stylelintrc.yml", "stylelint"),
    (".terraform.lock.hcl", "terraform"),
    (".zprofile", "bash"),
    (".zshenv", "bash"),
    (".zshrc", "bash"),
    ("babel.config.cjs", "babel"),
    ("babel.config.js", "babel"),
    ("babel.config.json", "babel"),
    ("babel.config.mjs", "babel"),
    ("biome.json", "biome"),
    ("biome.jsonc", "biome"),
    ("bootstrap.bundle.js", "bootstrap"),
    ("bootstrap.bundle.min.js", "bootstrap"),
    ("bootstrap.css", "bootstrap"),
    ("bootstrap.js", "bootstrap"),
    ("bootstrap.min.css", "bootstrap"),
    ("bootstrap.min.js", "bootstrap"),
    ("bun.lock", "bun"),
    ("bun.lockb", "bun"),
    ("bunfig.toml", "bun"),
    ("claude.md", "claude"),
    ("compose.yaml", "docker"),
    ("compose.yml", "docker"),
    ("docker-compose.override.yml", "docker"),
    ("docker-compose.yaml", "docker"),
    ("docker-compose.yml", "docker"),
    ("dockerfile", "docker"),
    ("eslint.config.cjs", "eslint"),
    ("eslint.config.js", "eslint"),
    ("eslint.config.mjs", "eslint"),
    ("eslint.config.mts", "eslint"),
    ("eslint.config.ts", "eslint"),
    ("gemfile", "ruby"),
    ("next.config.js", "nextjs"),
    ("next.config.mjs", "nextjs"),
    ("next.config.mts", "nextjs"),
    ("next.config.ts", "nextjs"),
    ("postcss.config.cjs", "postcss"),
    ("postcss.config.js", "postcss"),
    ("postcss.config.mjs", "postcss"),
    ("postcss.config.ts", "postcss"),
    ("prettier.config.cjs", "prettier"),
    ("prettier.config.js", "prettier"),
    ("prettier.config.mjs", "prettier"),
    ("rakefile", "ruby"),
    ("readme.md", "markdown"),
    ("stylelint.config.cjs", "stylelint"),
    ("stylelint.config.js", "stylelint"),
    ("stylelint.config.mjs", "stylelint"),
    ("svgo.config.cjs", "svgo"),
    ("svgo.config.js", "svgo"),
    ("svgo.config.mjs", "svgo"),
    ("svgo.config.ts", "svgo"),
    ("tailwind.config.cjs", "tailwind"),
    ("tailwind.config.js", "tailwind"),
    ("tailwind.config.mjs", "tailwind"),
    ("tailwind.config.ts", "tailwind"),
    ("vite.config.js", "vite"),
    ("vite.config.mjs", "vite"),
    ("vite.config.mts", "vite"),
    ("vite.config.ts", "vite"),
    ("webpack.config.babel.js", "webpack"),
    ("webpack.config.cjs", "webpack"),
    ("webpack.config.js", "webpack"),
    ("webpack.config.mjs", "webpack"),
    ("webpack.config.ts", "webpack"),
];
const EXTENSIONS: &[(&str, &str)] = &[
    ("7z", "zip"),
    ("astro", "astro"),
    ("AUTHORS", "text"),
    ("avif", "image"),
    ("bash", "bash"),
    ("bmp", "image"),
    ("bz2", "zip"),
    ("c", "c"),
    ("cc", "cpp"),
    ("cfg", "text"),
    ("CHANGELOG", "text"),
    ("cjs", "javascript"),
    ("code-workspace", "vscode"),
    ("conf", "text"),
    ("CONTRIBUTORS", "text"),
    ("cpp", "cpp"),
    ("csh", "bash"),
    ("css", "css"),
    ("csv", "table"),
    ("cts", "typescript"),
    ("cxx", "cpp"),
    ("db", "database"),
    ("editorconfig", "text"),
    ("env", "text"),
    ("env.development", "text"),
    ("env.local", "text"),
    ("env.production", "text"),
    ("eot", "font"),
    ("erb", "ruby"),
    ("fish", "bash"),
    ("gemspec", "ruby"),
    ("gif", "image"),
    ("go", "go"),
    ("gql", "graphql"),
    ("graphql", "graphql"),
    ("gz", "zip"),
    ("h", "c"),
    ("hh", "cpp"),
    ("hpp", "cpp"),
    ("htm", "html"),
    ("html", "html"),
    ("hxx", "cpp"),
    ("icns", "image"),
    ("ico", "image"),
    ("ini", "text"),
    ("inl", "cpp"),
    ("jar", "zip"),
    ("jpeg", "image"),
    ("jpg", "image"),
    ("js", "javascript"),
    ("json", "json"),
    ("json5", "json"),
    ("jsonc", "json"),
    ("jsonl", "json"),
    ("jsx", "javascript"),
    ("ksh", "bash"),
    ("less", "css"),
    ("LICENSE", "text"),
    ("log", "text"),
    ("markdown", "markdown"),
    ("mcp", "mcp"),
    ("md", "markdown"),
    ("mdx", "markdown"),
    ("mdx.tsx", "markdown"),
    ("mjs", "javascript"),
    ("mm", "cpp"),
    ("mts", "typescript"),
    ("ods", "table"),
    ("otf", "font"),
    ("png", "image"),
    ("postcss", "css"),
    ("py", "python"),
    ("pyi", "python"),
    ("pyw", "python"),
    ("pyx", "python"),
    ("rake", "ruby"),
    ("rar", "zip"),
    ("rb", "ruby"),
    ("rs", "rust"),
    ("rst", "text"),
    ("rtf", "text"),
    ("sass", "css"),
    ("scss", "css"),
    ("sh", "bash"),
    ("sql", "database"),
    ("sqlite", "database"),
    ("sqlite3", "database"),
    ("styl", "css"),
    ("svelte", "svelte"),
    ("svg", "svg"),
    ("swift", "swift"),
    ("tar", "zip"),
    ("tf", "terraform"),
    ("tfstate", "terraform"),
    ("tfvars", "terraform"),
    ("tgz", "zip"),
    ("tif", "image"),
    ("tiff", "image"),
    ("ts", "typescript"),
    ("tsv", "table"),
    ("tsx", "typescript"),
    ("ttf", "font"),
    ("txt", "text"),
    ("vue", "vue"),
    ("war", "zip"),
    ("wasm", "wasm"),
    ("wast", "wasm"),
    ("wat", "wasm"),
    ("webp", "image"),
    ("woff", "font"),
    ("woff2", "font"),
    ("xhtml", "html"),
    ("xls", "table"),
    ("xlsx", "table"),
    ("xz", "zip"),
    ("yaml", "yml"),
    ("yml", "yml"),
    ("zig", "zig"),
    ("zip", "zip"),
    ("zsh", "bash"),
];
const OVERRIDES: &[(&str, &str)] = &[
    ("jsx", "react"),
    ("sass", "sass"),
    ("scss", "sass"),
    ("tsx", "react"),
];

pub fn file_type_icon(path: &str, size: f32, dark: bool) -> AnyElement {
    let token = file_token(path);
    let color = color(token, dark);
    colored_svg(svg(token), color, size)
}

pub fn file_token(path: &str) -> &'static str {
    let file = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    if let Some((_, token)) = FILE_NAMES.iter().find(|(name, _)| *name == file) {
        return token;
    }
    let parts: Vec<_> = file.split('.').collect();
    for index in 1..parts.len() {
        let extension = parts[index..].join(".");
        if let Some((_, token)) = OVERRIDES.iter().find(|(name, _)| *name == extension) {
            return token;
        }
        if let Some((_, token)) = EXTENSIONS.iter().find(|(name, _)| *name == extension) {
            return token;
        }
    }
    "default"
}

fn color(token: &str, is_dark: bool) -> gpui_kit::Hsla {
    let (light, dark_color) = match token {
        "astro" | "database" | "vite" => (0xa631be, 0xd568ea),
        "bash" | "markdown" | "svgo" | "vue" => (0x199f43, 0x5ecc71),
        "biome" | "c" | "cpp" | "docker" | "python" | "typescript" | "webpack" | "vscode" => {
            (0x1a85d4, 0x69b1ff)
        }
        "css" | "bootstrap" | "eslint" | "terraform" | "wasm" => (0x693acf, 0x9d6afb),
        "claude" | "html" | "json" | "rust" | "svg" | "swift" | "zig" | "zip" => {
            (0xd47628, 0xffa359)
        }
        "javascript" | "babel" | "browserslist" => (0xd5a910, 0xffd452),
        "go" | "react" | "tailwind" | "oxc" => (0x1ca1c7, 0x68cdf2),
        "mcp" | "table" | "prettier" => (0x17a5af, 0x64d1db),
        "image" | "graphql" | "sass" => (0xd32a61, 0xff678d),
        "svelte" | "yml" | "npm" | "ruby" | "postcss" => (0xd52c36, 0xff6762),
        "bun" => (0x594c5b, 0x79697b),
        "git" => (0xff8c5b, 0xd5512f),
        _ => (0x84848a, 0xadadb1),
    };
    rgb(if is_dark { dark_color } else { light }).into()
}

fn svg(token: &str) -> &'static [u8] {
    match token {
        "astro" => include_bytes!("../assets/pierre/astro.svg"),
        "babel" => include_bytes!("../assets/pierre/babel.svg"),
        "bash" => include_bytes!("../assets/pierre/bash.svg"),
        "biome" => include_bytes!("../assets/pierre/biome.svg"),
        "bootstrap" => include_bytes!("../assets/pierre/bootstrap.svg"),
        "browserslist" => include_bytes!("../assets/pierre/browserslist.svg"),
        "bun" => include_bytes!("../assets/pierre/bun.svg"),
        "c" => include_bytes!("../assets/pierre/c.svg"),
        "claude" => include_bytes!("../assets/pierre/claude.svg"),
        "cpp" => include_bytes!("../assets/pierre/cpp.svg"),
        "css" => include_bytes!("../assets/pierre/css.svg"),
        "database" => include_bytes!("../assets/pierre/database.svg"),
        "default" => include_bytes!("../assets/pierre/default.svg"),
        "docker" => include_bytes!("../assets/pierre/docker.svg"),
        "eslint" => include_bytes!("../assets/pierre/eslint.svg"),
        "font" => include_bytes!("../assets/pierre/font.svg"),
        "git" => include_bytes!("../assets/pierre/git.svg"),
        "go" => include_bytes!("../assets/pierre/go.svg"),
        "graphql" => include_bytes!("../assets/pierre/graphql.svg"),
        "html" => include_bytes!("../assets/pierre/html.svg"),
        "image" => include_bytes!("../assets/pierre/image.svg"),
        "javascript" => include_bytes!("../assets/pierre/javascript.svg"),
        "json" => include_bytes!("../assets/pierre/json.svg"),
        "markdown" => include_bytes!("../assets/pierre/markdown.svg"),
        "mcp" => include_bytes!("../assets/pierre/mcp.svg"),
        "nextjs" => include_bytes!("../assets/pierre/nextjs.svg"),
        "npm" => include_bytes!("../assets/pierre/npm.svg"),
        "oxc" => include_bytes!("../assets/pierre/oxc.svg"),
        "postcss" => include_bytes!("../assets/pierre/postcss.svg"),
        "prettier" => include_bytes!("../assets/pierre/prettier.svg"),
        "python" => include_bytes!("../assets/pierre/python.svg"),
        "react" => include_bytes!("../assets/pierre/react.svg"),
        "ruby" => include_bytes!("../assets/pierre/ruby.svg"),
        "rust" => include_bytes!("../assets/pierre/rust.svg"),
        "sass" => include_bytes!("../assets/pierre/sass.svg"),
        "stylelint" => include_bytes!("../assets/pierre/stylelint.svg"),
        "svelte" => include_bytes!("../assets/pierre/svelte.svg"),
        "svg" => include_bytes!("../assets/pierre/svg.svg"),
        "svgo" => include_bytes!("../assets/pierre/svgo.svg"),
        "swift" => include_bytes!("../assets/pierre/swift.svg"),
        "table" => include_bytes!("../assets/pierre/table.svg"),
        "tailwind" => include_bytes!("../assets/pierre/tailwind.svg"),
        "terraform" => include_bytes!("../assets/pierre/terraform.svg"),
        "text" => include_bytes!("../assets/pierre/text.svg"),
        "typescript" => include_bytes!("../assets/pierre/typescript.svg"),
        "vite" => include_bytes!("../assets/pierre/vite.svg"),
        "vscode" => include_bytes!("../assets/pierre/vscode.svg"),
        "vue" => include_bytes!("../assets/pierre/vue.svg"),
        "wasm" => include_bytes!("../assets/pierre/wasm.svg"),
        "webpack" => include_bytes!("../assets/pierre/webpack.svg"),
        "yml" => include_bytes!("../assets/pierre/yml.svg"),
        "zig" => include_bytes!("../assets/pierre/zig.svg"),
        "zip" => include_bytes!("../assets/pierre/zip.svg"),
        _ => include_bytes!("../assets/pierre/default.svg"),
    }
}

pub fn colored_svg(source: &'static [u8], color: gpui_kit::Hsla, size: f32) -> AnyElement {
    let rgb = color.to_rgb();
    let colour = ((rgb.r * 255.).round() as u32) << 16
        | ((rgb.g * 255.).round() as u32) << 8
        | (rgb.b * 255.).round() as u32;
    static CACHE: LazyLock<Mutex<HashMap<(usize, u32), Arc<Image>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = (source.as_ptr() as usize, colour);
    let image = CACHE
        .lock()
        .expect("icon cache lock")
        .entry(key)
        .or_insert_with(|| {
            let hex = format!("#{colour:06x}");
            let svg = String::from_utf8_lossy(source)
                .replace("currentColor", &hex)
                .replace("currentcolor", &hex);
            Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
        })
        .clone();
    img(image)
        .size(gpui_kit::px(size))
        .opacity(color.a)
        .flex_none()
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::file_token;
    #[test]
    fn pierre_filename_priority() {
        assert_eq!(file_token(".prettierrc.yaml"), "prettier");
        assert_eq!(file_token("src/view.tsx"), "react");
    }
}

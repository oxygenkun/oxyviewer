//! Generate the WebView call signatures from the same commands Tauri registers.
//! Only the development tool depends on the Rust parser.
use heck::ToLowerCamelCase;
use std::{collections::BTreeMap, fs, path::Path};
use syn::{
    FnArg, GenericArgument, Item, Macro, Pat, PathArguments, ReturnType, Signature, Token, Type,
    punctuated::Punctuated, visit::Visit,
};

#[derive(Default)]
struct Handler(Vec<String>);

impl<'ast> Visit<'ast> for Handler {
    fn visit_macro(&mut self, mac: &'ast Macro) {
        if mac.path.segments.last().unwrap().ident == "generate_handler" {
            let registered = mac
                .parse_body_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                .expect("expected a list of command paths in generate_handler!");
            for path in registered {
                self.0.push(path.segments.last().unwrap().ident.to_string());
            }
        }
    }
}

fn path_name(ty: &Type) -> String {
    match ty {
        Type::Path(path) => path.path.segments.last().unwrap().ident.to_string(),
        _ => String::new(),
    }
}

// DTOs come from the ts-rs exporter. Only wire containers, primitives and
// desktop-specific inputs need translation here. Reject unsupported shapes.
fn wire_type(ty: &Type) -> String {
    match ty {
        Type::Tuple(tuple) if tuple.elems.is_empty() => "void".into(),
        Type::Tuple(tuple) => {
            let items = tuple.elems.iter().map(wire_type).collect::<Vec<_>>();
            format!("[{}]", items.join(", "))
        }
        Type::Array(array) => {
            let syn::Expr::Lit(expr) = &array.len else {
                panic!("expected a fixed array length")
            };
            let syn::Lit::Int(len) = &expr.lit else {
                panic!("expected an integer length")
            };
            let items = vec![wire_type(&array.elem); len.base10_parse().unwrap()];
            format!("[{}]", items.join(", "))
        }
        Type::Path(path) => {
            let name = path_name(ty);
            let args = &path.path.segments.last().unwrap().arguments;
            if let PathArguments::AngleBracketed(args) = args {
                let Some(GenericArgument::Type(inner)) = args.args.first() else {
                    panic!("unsupported command type {name}");
                };
                let inner = wire_type(inner);
                return match name.as_str() {
                    "Result" => inner,
                    "Option" => format!("{inner} | null"),
                    "Vec" => format!("Array<{inner}>"),
                    _ => panic!("unsupported command container {name}"),
                };
            }
            match name.as_str() {
                "String" | "PathBuf" => "string".into(),
                "usize" | "u8" | "u16" | "u32" | "u64" | "i32" | "i64" | "f32" | "f64" => {
                    "number".into()
                }
                "bool" => "boolean".into(),
                // Only the ID crosses this boundary. The sender owns the message type.
                "JavaScriptChannelId" => "Omit<Channel, 'onmessage'>".into(),
                // Query fields with serde defaults can be omitted by the UI.
                "AssetQuery" => "AssetQuery".into(),
                _ => format!("Native.{name}"),
            }
        }
        _ => panic!("unsupported IPC type"),
    }
}

fn signature(function: &Signature) -> String {
    let mut fields = Vec::new();
    for input in &function.inputs {
        let FnArg::Typed(arg) = input else {
            panic!("unexpected command receiver")
        };
        let name = path_name(&arg.ty);
        if matches!(
            name.as_str(),
            "State" | "AppHandle" | "Window" | "Webview" | "WebviewWindow"
        ) {
            continue;
        }
        let Pat::Ident(pattern) = &*arg.pat else {
            panic!("expected named command argument")
        };
        let key = pattern.ident.to_string().to_lower_camel_case();
        let optional = if name == "Option" { "?" } else { "" };
        fields.push(format!("{key}{optional}: {}", wire_type(&arg.ty)));
    }
    let args = if fields.is_empty() {
        String::new()
    } else {
        format!("args: {{ {} }}", fields.join(", "))
    };
    let result = match &function.output {
        ReturnType::Default => "void".into(),
        ReturnType::Type(_, ty) => wire_type(ty),
    };
    format!("({args}) => {result}")
}

fn collect(file: syn::File, commands: &mut BTreeMap<String, String>) {
    for item in file.items {
        let Item::Fn(function) = item else { continue };
        let Some(attr) = function.attrs.iter().find(|a| {
            let mut segments = a.path().segments.iter();
            segments.next().is_some_and(|s| s.ident == "tauri")
                && segments.next().is_some_and(|s| s.ident == "command")
        }) else {
            continue;
        };
        let name = function.sig.ident.to_string();
        assert!(
            matches!(attr.meta, syn::Meta::Path(_)),
            "unsupported command attribute on {name}"
        );
        let previous = commands.insert(name.clone(), signature(&function.sig));
        assert!(previous.is_none(), "duplicate command {name}");
    }
}

fn generate(src: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let mut handler = Handler::default();
    handler.visit_file(&syn::parse_file(&fs::read_to_string(src.join("lib.rs"))?)?);
    assert!(!handler.0.is_empty(), "missing generate_handler!");
    let mut commands = BTreeMap::new();
    let mut files = vec![src.join("video.rs"), src.join("commands.rs")];
    for entry in fs::read_dir(src.join("commands"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    for path in files {
        collect(syn::parse_file(&fs::read_to_string(path)?)?, &mut commands);
    }
    let mut output = String::from(
        "// Generated by pnpm contracts:generate. Do not edit.\n\n\
        import type { Channel } from '@tauri-apps/api/core';\n\
        import type { AssetQuery } from '../types';\n\
        import type * as Native from './contracts';\n\n\
        export type DesktopCommands = {\n",
    );
    handler.0.sort();
    for name in handler.0 {
        let sig = commands
            .remove(&name)
            .unwrap_or_else(|| panic!("missing or duplicate command {name}"));
        output.push_str(&format!("  {name}: {sig};\n"));
    }
    assert!(
        commands.is_empty(),
        "unregistered commands: {:?}",
        commands.keys()
    );
    output.push_str("};\n");
    Ok(output)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let desktop = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = generate(&desktop.join("src"))?;
    let path = desktop.join("../src/generated/commands.ts");
    if std::env::args().any(|arg| arg == "--check") {
        if fs::read_to_string(path)?.replace("\r\n", "\n") != output {
            return Err("desktop command contracts differ; run pnpm contracts:generate".into());
        }
    } else {
        fs::write(path, output)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_command_inputs_and_reply_without_injected_state() {
        let sig = syn::parse_quote! {
            async fn render(
                state: tauri::State<'_, AppState>,
                webview: tauri::Webview,
                request_id: String,
                frame: Option<([f64; 4], bool)>
            ) -> Result<Vec<PreviewResult>, String>
        };
        assert_eq!(
            signature(&sig),
            "(args: { requestId: string, frame?: [[number, number, number, number], boolean] | null }) => Array<Native.PreviewResult>"
        );
        assert_eq!(
            signature(&syn::parse_quote!(fn close(app: AppHandle))),
            "() => void"
        );
    }

    #[test]
    #[should_panic(expected = "unsupported command attribute")]
    fn rejects_unhandled_wire_renames() {
        collect(
            syn::parse_quote! {
                #[tauri::command(rename_all = "snake_case")]
                fn render(request_id: String) {}
            },
            &mut BTreeMap::new(),
        );
    }
}

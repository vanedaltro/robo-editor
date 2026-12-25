//! `#[main]`, `#[handler]` and `#[ram]` for the simulator.
use proc_macro::{Delimiter, Group, Ident, Span, TokenStream, TokenTree};

fn error(span: Span, message: &str) -> TokenStream {
    let text: TokenStream = format!("::core::compile_error!({message:?});").parse().unwrap();
    text.into_iter()
        .map(|mut t| {
            t.set_span(span);
            t
        })
        .collect()
}

/// A function split at the places the macros change.
struct Function {
    attributes: TokenStream,
    visibility: TokenStream,
    qualifiers: Vec<TokenTree>,
    name: Ident,
    arguments: Group,
    /// Return type and body.
    rest: TokenStream,
}

fn parse(item: TokenStream) -> Result<Function, TokenStream> {
    let mut tokens = item.into_iter().peekable();
    let (mut attributes, mut visibility, mut qualifiers) = (TokenStream::new(), TokenStream::new(), Vec::new());
    while matches!(tokens.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '#') {
        attributes.extend(tokens.by_ref().take(2));
    }
    if matches!(tokens.peek(), Some(TokenTree::Ident(i)) if i.to_string() == "pub") {
        visibility.extend(tokens.next());
        if matches!(tokens.peek(), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis) {
            visibility.extend(tokens.next());
        }
    }
    for token in tokens.by_ref() {
        if matches!(&token, TokenTree::Ident(i) if i.to_string() == "fn") {
            break;
        }
        qualifiers.push(token);
    }
    match (tokens.next(), tokens.next()) {
        (Some(TokenTree::Ident(name)), Some(TokenTree::Group(arguments))) => {
            Ok(Function { attributes, visibility, qualifiers, name, arguments, rest: tokens.collect() })
        }
        (Some(token), _) => Err(error(token.span(), "expected a plain function here, without generic parameters")),
        _ => Err(error(Span::call_site(), "expected a function")),
    }
}

impl Function {
    fn has(&self, word: &str) -> bool {
        self.qualifiers.iter().any(|t| t.to_string() == word)
    }
}

#[proc_macro_attribute]
pub fn main(args: TokenStream, item: TokenStream) -> TokenStream {
    if let Some(token) = args.into_iter().next() {
        return error(token.span(), "This attribute accepts no arguments");
    }
    let mut out = item.clone();
    let f = match parse(item) {
        Ok(f) => f,
        Err(e) => return e,
    };
    let span = f.name.span();
    if f.has("async") {
        return error(span, "The simulator does not run async programs (embassy) yet. Use a plain `fn main() -> !`, or a real board.");
    }
    if !f.arguments.stream().is_empty() || !f.rest.to_string().replace(' ', "").starts_with("->!") {
        return error(span, "The main function must have the signature `fn main() -> !`");
    }
    let start: TokenStream = format!(
        "#[doc(hidden)] #[unsafe(export_name = \"main\")] pub extern \"C\" fn __solder_start() -> i32 {{ ::esp_hal::__simulator::start({}) }}",
        f.name
    )
    .parse()
    .unwrap();
    out.extend(start);
    out
}

#[proc_macro_attribute]
pub fn handler(args: TokenStream, item: TokenStream) -> TokenStream {
    let mut args = args.into_iter();
    let priority = match (args.next(), args.next()) {
        (None, _) => "::esp_hal::interrupt::Priority::min()".parse().unwrap(),
        (Some(TokenTree::Ident(i)), Some(TokenTree::Punct(p))) if i.to_string() == "priority" && p.as_char() == '=' => args.collect::<TokenStream>(),
        (Some(token), _) => return error(token.span(), "expected `priority = <value>`"),
    };
    let f = match parse(item) {
        Ok(f) => f,
        Err(e) => return e,
    };
    if !f.arguments.stream().is_empty() || f.has("async") || f.has("extern") || f.has("const") {
        return error(f.name.span(), "`#[handler]` handlers must have the signature `fn()` in the simulator");
    }
    let hidden = Ident::new(&format!("__esp_hal_internal_{}", f.name), Span::call_site());
    let mut out = f.attributes;
    out.extend(f.qualifiers.into_iter().collect::<TokenStream>());
    out.extend("extern \"C\" fn".parse::<TokenStream>().unwrap());
    out.extend([TokenTree::Ident(hidden.clone()), TokenTree::Group(f.arguments)]);
    out.extend(f.rest);
    out.extend("#[allow(non_upper_case_globals)]".parse::<TokenStream>().unwrap());
    out.extend(f.visibility);
    out.extend("const".parse::<TokenStream>().unwrap());
    out.extend([TokenTree::Ident(f.name)]);
    out.extend(": ::esp_hal::interrupt::InterruptHandler = ::esp_hal::interrupt::InterruptHandler::new".parse::<TokenStream>().unwrap());
    let mut call = TokenStream::from(TokenTree::Ident(hidden));
    call.extend(",".parse::<TokenStream>().unwrap());
    call.extend(priority);
    out.extend([TokenTree::Group(Group::new(Delimiter::Parenthesis, call))]);
    out.extend(";".parse::<TokenStream>().unwrap());
    out
}

/// Where code sits in memory makes no difference on a computer, but data that
/// must survive a reset would be lost, so that is refused.
#[proc_macro_attribute]
pub fn ram(args: TokenStream, item: TokenStream) -> TokenStream {
    match args.into_iter().next() {
        Some(token) => error(token.span(), "The simulator only knows `#[ram]` without arguments"),
        None => item,
    }
}

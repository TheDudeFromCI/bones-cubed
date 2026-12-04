use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use quote::{format_ident, quote};
use syn::{DeriveInput, LitStr, parse_macro_input};

#[proc_macro_derive(ActorState, attributes(actor_state))]
pub fn derive_actor_state(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn expand(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let mut name: Option<LitStr> = None;
    for attr in input
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("actor_state"))
    {
        attr.parse_nested_meta(|meta| {
            if !meta.path.is_ident("name") {
                return Err(meta.error("expected name"));
            }
            if name.is_some() {
                return Err(meta.error("duplicate actor state name"));
            }
            name = Some(meta.value()?.parse()?);
            Ok(())
        })?;
    }
    let ident = &input.ident;
    let name = name
        .ok_or_else(|| syn::Error::new_spanned(ident, "expected #[actor_state(name = \"...\")]"))?;
    if name.value().is_empty() {
        return Err(syn::Error::new_spanned(
            &name,
            "actor state name cannot be empty",
        ));
    }
    let actor = match crate_name("bones-cubed-actor") {
        Ok(FoundCrate::Name(name)) => {
            let name = format_ident!("{name}");
            quote!(::#name)
        }
        Ok(FoundCrate::Itself) => quote!(::bones_cubed_actor),
        Err(_) => {
            let name = match crate_name("bones-cubed") {
                Ok(FoundCrate::Name(name)) => format_ident!("{name}"),
                _ => format_ident!("bones_cubed"),
            };
            quote!(::#name::actor)
        }
    };
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #actor::ActorState for #ident #type_generics #where_clause {
            const NAME: &'static str = #name;
        }
    })
}

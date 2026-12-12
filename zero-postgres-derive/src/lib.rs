#[cfg(test)]
mod tests;

use proc_macro::TokenStream;
use proc_macro2::Literal;
use quote::{quote, quote_spanned};
use syn::{
    Data, DeriveInput, Fields, LitBool, LitStr, Meta, ext::IdentExt, parse_macro_input,
    spanned::Spanned,
};

/// Derive macro for `FromRow` trait.
///
/// Generates an implementation that matches column names to struct fields.
///
/// # Example
///
/// ```ignore
/// #[derive(FromRow)]
/// struct User {
///     name: String,
///     age: i32,
/// }
/// ```
///
/// # Strict Mode
///
/// By default, unknown columns are silently skipped. Use `#[from_row(strict)]`
/// to error on unknown columns:
///
/// ```ignore
/// #[derive(FromRow)]
/// #[from_row(strict)]
/// struct User {
///     name: String,
///     age: i32,
/// }
/// ```
#[proc_macro_derive(FromRow, attributes(from_row))]
pub fn derive_from_row(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    let name = &input.ident;
    let generics = &input.generics;
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    // Check for #[from_row(strict)]
    let strict = input.attrs.iter().any(|attr| {
        if !attr.path().is_ident("from_row") {
            return false;
        }
        match &attr.meta {
            Meta::List(list) => list.tokens.to_string().contains("strict"),
            _ => false,
        }
    });

    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => &fields.named,
            _ => panic!("FromRow only supports structs with named fields"),
        },
        _ => panic!("FromRow only supports structs"),
    };

    let field_names: Vec<_> = fields
        .iter()
        .map(|f| f.ident.as_ref().expect("named fields always have idents"))
        .collect();
    let field_types: Vec<_> = fields.iter().map(|f| &f.ty).collect();
    let field_name_strs: Vec<_> = field_names.iter().map(|n| n.unraw().to_string()).collect();

    // Generate MaybeUninit declarations
    let uninit_decls = field_names
        .iter()
        .zip(field_types.iter())
        .map(|(name, ty)| {
            quote! {
                let mut #name: ::core::mem::MaybeUninit<#ty> = ::core::mem::MaybeUninit::uninit();
            }
        });

    // Generate set flags
    let set_flag_names: Vec<_> = (0..field_names.len())
        .map(|index| syn::Ident::new(&format!("__set_{index}"), proc_macro2::Span::mixed_site()))
        .collect();

    let set_flag_decls = set_flag_names.iter().map(|flag| {
        quote! { let mut #flag = false; }
    });

    // Generate match arms for text decoding
    let match_arms_text = field_names.iter().zip(field_types.iter()).zip(set_flag_names.iter()).zip(field_name_strs.iter()).map(|(((name, ty), flag), name_str)| {
        quote! {
            #name_str => {
                if #flag {
                    return Err(::zero_postgres::RowDecodeError::shape::<Self>(format!("duplicate column: {}", #name_str)));
                }
                let __val: #ty = match __value {
                    None => ::zero_postgres::conversion::FromWireValue::from_null(__field.type_oid()),
                    Some(__bytes) => ::zero_postgres::conversion::FromWireValue::from_text(__field.type_oid(), __bytes, __types),
                }
                .map_err(|__source| ::zero_postgres::RowDecodeError::Column { index: __index, source: __source })?;
                #name.write(__val);
                #flag = true;
            }
        }
    });

    // Generate match arms for binary decoding
    let match_arms_binary = field_names.iter().zip(field_types.iter()).zip(set_flag_names.iter()).zip(field_name_strs.iter()).map(|(((name, ty), flag), name_str)| {
        quote! {
            #name_str => {
                if #flag {
                    return Err(::zero_postgres::RowDecodeError::shape::<Self>(format!("duplicate column: {}", #name_str)));
                }
                let __val: #ty = match __value {
                    None => ::zero_postgres::conversion::FromWireValue::from_null(__field.type_oid()),
                    Some(__bytes) => ::zero_postgres::conversion::FromWireValue::from_binary(__field.type_oid(), __bytes, __types),
                }
                .map_err(|__source| ::zero_postgres::RowDecodeError::Column { index: __index, source: __source })?;
                #name.write(__val);
                #flag = true;
            }
        }
    });

    // Generate fallback arm based on strict mode
    let fallback_arm = if strict {
        quote! {
            __unknown => {
                return Err(::zero_postgres::RowDecodeError::shape::<Self>(format!("unknown column: {}", __unknown)));
            }
        }
    } else {
        quote! {
            _ => {
                // Skip unknown column
            }
        }
    };

    // Generate initialization checks
    let init_checks = field_names
        .iter()
        .zip(set_flag_names.iter())
        .zip(field_name_strs.iter())
        .map(|((_name, flag), name_str)| {
            quote! {
                if !#flag {
                    return Err(::zero_postgres::RowDecodeError::shape::<Self>(format!("missing column: {}", #name_str)));
                }
            }
        });

    // Generate struct construction
    let field_inits = field_names.iter().map(|name| {
        quote! {
            #name: unsafe { #name.assume_init() }
        }
    });

    // Clone iterators for text implementation
    let uninit_decls_text = uninit_decls.clone();
    let set_flag_decls_text = set_flag_decls.clone();
    let init_checks_text = init_checks.clone();
    let field_inits_text = field_inits.clone();

    // Clone for binary implementation
    let uninit_decls_binary = field_names
        .iter()
        .zip(field_types.iter())
        .map(|(name, ty)| {
            quote! {
                let mut #name: ::core::mem::MaybeUninit<#ty> = ::core::mem::MaybeUninit::uninit();
            }
        });

    let set_flag_decls_binary = set_flag_names.iter().map(|flag| {
        quote! { let mut #flag = false; }
    });

    let init_checks_binary = field_names
        .iter()
        .zip(set_flag_names.iter())
        .zip(field_name_strs.iter())
        .map(|((_name, flag), name_str)| {
            quote! {
                if !#flag {
                    return Err(::zero_postgres::RowDecodeError::shape::<Self>(format!("missing column: {}", #name_str)));
                }
            }
        });

    let field_inits_binary = field_names.iter().map(|name| {
        quote! {
            #name: unsafe { #name.assume_init() }
        }
    });

    let expanded = quote! {
        impl #impl_generics ::zero_postgres::conversion::FromRow<'_> for #name #ty_generics #where_clause {
            fn from_row_text(
                __cols: &[::zero_postgres::protocol::backend::query::FieldDescription],
                __row: ::zero_postgres::protocol::backend::query::DataRow<'_>,
                __types: &::zero_postgres::conversion::TypeRegistry,
            ) -> ::core::result::Result<Self, ::zero_postgres::RowDecodeError> {
                #(#uninit_decls_text)*
                #(#set_flag_decls_text)*

                let mut __values = __row.iter();

                for (__index, __field) in __cols.iter().enumerate() {
                    let __value = __values.next().flatten();
                    let __col_name = __field.name;
                    match __col_name {
                        #(#match_arms_text)*
                        #fallback_arm
                    }
                }

                #(#init_checks_text)*

                Ok(Self {
                    #(#field_inits_text),*
                })
            }

            fn from_row_binary(
                __cols: &[::zero_postgres::protocol::backend::query::FieldDescription],
                __row: ::zero_postgres::protocol::backend::query::DataRow<'_>,
                __types: &::zero_postgres::conversion::TypeRegistry,
            ) -> ::core::result::Result<Self, ::zero_postgres::RowDecodeError> {
                #(#uninit_decls_binary)*
                #(#set_flag_decls_binary)*

                let mut __values = __row.iter();

                for (__index, __field) in __cols.iter().enumerate() {
                    let __value = __values.next().flatten();
                    let __col_name = __field.name;
                    match __col_name {
                        #(#match_arms_binary)*
                        #fallback_arm
                    }
                }

                #(#init_checks_binary)*

                Ok(Self {
                    #(#field_inits_binary),*
                })
            }
        }
    };

    TokenStream::from(expanded)
}

/// Derive macro for `RefFromRow` trait - zero-copy row decoding.
///
/// This macro generates a zero-copy implementation that returns a reference
/// directly into the row buffer.
///
/// # Requirements
///
/// - Struct must derive `zerocopy::{FromBytes, KnownLayout, Immutable}`
/// - Struct must have `#[repr(C, packed)]` attribute
/// - All fields must be `LengthPrefixed<T>` where `T` implements `FixedWireSize`
/// - All columns must be `NOT NULL` (no `Option<T>` support)
/// - Only works with binary format (extended queries)
///
/// # PostgreSQL Wire Format
///
/// PostgreSQL's binary protocol includes a 4-byte length prefix before each
/// column value. Use `LengthPrefixed<T>` to account for this in the struct layout.
///
/// # Example
///
/// ```ignore
/// use zero_postgres::conversion::ref_row::{RefFromRow, LengthPrefixed, I64BE, I32BE};
/// use zerocopy::{FromBytes, Immutable, KnownLayout};
///
/// #[derive(FromBytes, KnownLayout, Immutable, RefFromRow)]
/// #[repr(C, packed)]
/// struct UserStats {
///     user_id: LengthPrefixed<I64BE>,     // 4 + 8 = 12 bytes
///     login_count: LengthPrefixed<I32BE>, // 4 + 4 = 8 bytes
/// }
/// // Total wire size: 20 bytes
/// ```
#[proc_macro_derive(RefFromRow)]
pub fn derive_ref_from_row(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    let name = &input.ident;

    // Check for #[repr(C, packed)]
    let has_repr_c_packed = input.attrs.iter().any(|attr| {
        if !attr.path().is_ident("repr") {
            return false;
        }
        let tokens = match &attr.meta {
            Meta::List(list) => list.tokens.to_string(),
            _ => return false,
        };
        tokens.contains("C") && tokens.contains("packed")
    });

    if !has_repr_c_packed {
        return syn::Error::new(
            input.ident.span(),
            "RefFromRow requires #[repr(C, packed)] on the struct",
        )
        .to_compile_error()
        .into();
    }

    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => &fields.named,
            _ => {
                return syn::Error::new(
                    input.ident.span(),
                    "RefFromRow only supports structs with named fields",
                )
                .to_compile_error()
                .into();
            }
        },
        _ => {
            return syn::Error::new(input.ident.span(), "RefFromRow only supports structs")
                .to_compile_error()
                .into();
        }
    };

    let field_types: Vec<_> = fields.iter().map(|f| &f.ty).collect();

    // Each field must be `LengthPrefixed<_>`; a mismatch is a type error on that field.
    let length_prefixed_checks = field_types.iter().map(|ty| {
        quote_spanned! {ty.span()=>
            let _: ::core::marker::PhantomData<
                ::zero_postgres::conversion::ref_row::LengthPrefixed<_>,
            > = ::core::marker::PhantomData::<#ty>;
        }
    });

    let wire_sizes: Vec<_> = field_types
        .iter()
        .map(|ty| {
            quote_spanned! {ty.span()=>
                <#ty as ::zero_postgres::conversion::ref_row::FixedWireSize>::WIRE_SIZE
            }
        })
        .collect();

    let expanded = quote! {
        impl<'a> ::zero_postgres::conversion::ref_row::RefFromRow<'a> for #name {
            fn ref_from_row_binary(
                cols: &[::zero_postgres::protocol::backend::query::FieldDescription],
                row: ::zero_postgres::protocol::backend::query::DataRow<'a>,
            ) -> ::core::result::Result<&'a Self, ::zero_postgres::RowDecodeError> {
                #(#length_prefixed_checks)*
                const WIRE_SIZES: &[usize] = &[#(#wire_sizes),*];
                const {
                    assert!(
                        ::core::mem::size_of::<#name>() == 0 #(+ #wire_sizes)*,
                        "RefFromRow struct layout does not match the wire format",
                    );
                }
                ::zero_postgres::conversion::ref_row::ref_from_data_row(cols, row, WIRE_SIZES)
            }
        }
    };

    TokenStream::from(expanded)
}

#[derive(Clone, Copy)]
enum LabelCase {
    Lower,
    Upper,
    Pascal,
    Camel,
    Snake,
    ScreamingSnake,
    Kebab,
    ScreamingKebab,
}

impl LabelCase {
    fn parse(value: &LitStr) -> syn::Result<Self> {
        match value.value().as_str() {
            "lowercase" => Ok(Self::Lower),
            "UPPERCASE" => Ok(Self::Upper),
            "PascalCase" => Ok(Self::Pascal),
            "camelCase" => Ok(Self::Camel),
            "snake_case" => Ok(Self::Snake),
            "SCREAMING_SNAKE_CASE" => Ok(Self::ScreamingSnake),
            "kebab-case" => Ok(Self::Kebab),
            "SCREAMING-KEBAB-CASE" => Ok(Self::ScreamingKebab),
            _ => Err(syn::Error::new(
                value.span(),
                "unknown case; expected one of \"lowercase\", \"UPPERCASE\", \"PascalCase\", \"camelCase\", \"snake_case\", \"SCREAMING_SNAKE_CASE\", \"kebab-case\", \"SCREAMING-KEBAB-CASE\"",
            )),
        }
    }

    fn apply(self, pascal_case: &str) -> String {
        match self {
            Self::Lower => pascal_case.to_lowercase(),
            Self::Upper => pascal_case.to_uppercase(),
            Self::Pascal => pascal_case.to_owned(),
            Self::Camel => {
                let mut chars = pascal_case.chars();
                match chars.next() {
                    Some(first) => first.to_lowercase().chain(chars).collect(),
                    None => String::new(),
                }
            }
            Self::Snake => lowercase_words_joined_by(pascal_case, '_'),
            Self::ScreamingSnake => lowercase_words_joined_by(pascal_case, '_').to_uppercase(),
            Self::Kebab => lowercase_words_joined_by(pascal_case, '-'),
            Self::ScreamingKebab => lowercase_words_joined_by(pascal_case, '-').to_uppercase(),
        }
    }
}

fn lowercase_words_joined_by(pascal_case: &str, separator: char) -> String {
    let mut joined = String::with_capacity(pascal_case.len() + 4);
    for (index, character) in pascal_case.char_indices() {
        if index > 0 && character.is_uppercase() {
            joined.push(separator);
        }
        joined.extend(character.to_lowercase());
    }
    joined
}

struct PgEnumAttributes {
    name: Option<LitStr>,
    case: Option<LabelCase>,
    strict: Option<bool>,
}

impl PgEnumAttributes {
    fn parse(input: &DeriveInput) -> syn::Result<Self> {
        let mut attributes = Self {
            name: None,
            case: None,
            strict: None,
        };
        for attr in &input.attrs {
            if !attr.path().is_ident("pg_enum") {
                continue;
            }
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("name") {
                    if attributes.name.is_some() {
                        return Err(meta.error("duplicate `name`"));
                    }
                    attributes.name = Some(meta.value()?.parse()?);
                    Ok(())
                } else if meta.path.is_ident("case") {
                    if attributes.case.is_some() {
                        return Err(meta.error("duplicate `case`"));
                    }
                    let value: LitStr = meta.value()?.parse()?;
                    attributes.case = Some(LabelCase::parse(&value)?);
                    Ok(())
                } else if meta.path.is_ident("strict") {
                    if attributes.strict.is_some() {
                        return Err(meta.error("duplicate `strict`"));
                    }
                    let value: LitBool = meta.value()?.parse()?;
                    attributes.strict = Some(value.value);
                    Ok(())
                } else {
                    Err(meta
                        .error("unknown pg_enum attribute; expected `name`, `case` or `strict`"))
                }
            })?;
        }
        Ok(attributes)
    }
}

fn expand_pg_enum(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let ident = &input.ident;
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new(ident.span(), "PgEnum only supports enums"));
    };
    if data.variants.is_empty() {
        return Err(syn::Error::new(
            ident.span(),
            "PgEnum requires at least one variant",
        ));
    }
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new(
            input.generics.span(),
            "PgEnum does not support generic enums",
        ));
    }

    let attributes = PgEnumAttributes::parse(input)?;
    let rust_name = ident.unraw().to_string();
    let pg_type_name = match &attributes.name {
        Some(name) => name.value(),
        None => LabelCase::Snake.apply(&rust_name),
    };

    let mut variant_idents = Vec::with_capacity(data.variants.len());
    let mut labels: Vec<String> = Vec::with_capacity(data.variants.len());
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(syn::Error::new(
                variant.span(),
                "PgEnum only supports unit variants",
            ));
        }
        let variant_name = variant.ident.unraw().to_string();
        let label = match attributes.case {
            Some(case) => case.apply(&variant_name),
            None => variant_name,
        };
        if labels.contains(&label) {
            return Err(syn::Error::new(
                variant.span(),
                format!("duplicate enum label \"{}\"", label),
            ));
        }
        variant_idents.push(&variant.ident);
        labels.push(label);
    }

    let label_patterns = labels
        .iter()
        .map(|label| Literal::byte_string(label.as_bytes()));
    let length_prefixed_labels = labels.iter().map(|label| {
        let mut length_prefixed = (label.len() as i32).to_be_bytes().to_vec();
        length_prefixed.extend_from_slice(label.as_bytes());
        Literal::byte_string(&length_prefixed)
    });

    let type_mismatch_description = format!(
        "the TypeRegistry does not have this oid as PostgreSQL type \"{}\"",
        pg_type_name
    );
    let unknown_label_description =
        format!("unknown label of PostgreSQL enum \"{}\"", pg_type_name);
    let decode_oid_check = if attributes.strict == Some(false) {
        quote! {}
    } else {
        quote! {
            if !__types.is_named(__oid, #pg_type_name) {
                return ::core::result::Result::Err(
                    ::zero_postgres::ValueDecodeError::new::<Self>(
                        __oid,
                        ::zero_postgres::ConversionReason::TypeMismatch(#type_mismatch_description),
                    ),
                );
            }
        }
    };
    let encode_oid_check = if attributes.strict == Some(false) {
        quote! {}
    } else {
        quote! {
            if !__types.is_named(__target_oid, #pg_type_name) {
                return ::core::result::Result::Err(
                    ::zero_postgres::ValueEncodeError::new::<Self>(
                        __target_oid,
                        ::zero_postgres::ConversionReason::TypeMismatch(#type_mismatch_description),
                    ),
                );
            }
        }
    };

    Ok(quote! {
        impl ::zero_postgres::conversion::FromWireValue<'_> for #ident {
            fn from_text(
                __oid: ::zero_postgres::protocol::types::Oid,
                __bytes: &[u8],
                __types: &::zero_postgres::conversion::TypeRegistry,
            ) -> ::core::result::Result<Self, ::zero_postgres::ValueDecodeError> {
                <Self as ::zero_postgres::conversion::FromWireValue<'_>>::from_binary(
                    __oid, __bytes, __types,
                )
            }

            fn from_binary(
                __oid: ::zero_postgres::protocol::types::Oid,
                __bytes: &[u8],
                __types: &::zero_postgres::conversion::TypeRegistry,
            ) -> ::core::result::Result<Self, ::zero_postgres::ValueDecodeError> {
                #decode_oid_check
                match __bytes {
                    #(#label_patterns => ::core::result::Result::Ok(Self::#variant_idents),)*
                    _ => ::core::result::Result::Err(::zero_postgres::ValueDecodeError::malformed::<Self>(
                        __oid,
                        #unknown_label_description,
                    )),
                }
            }
        }

        impl ::zero_postgres::conversion::ToWireValue for #ident {
            fn natural_oid(
                __types: &::zero_postgres::conversion::TypeRegistry,
            ) -> ::core::option::Option<::zero_postgres::protocol::types::Oid> {
                __types.oid_by_name(#pg_type_name)
            }

            fn encode(
                &self,
                __target_oid: ::zero_postgres::protocol::types::Oid,
                __buf: &mut ::std::vec::Vec<u8>,
                __types: &::zero_postgres::conversion::TypeRegistry,
            ) -> ::core::result::Result<(), ::zero_postgres::ValueEncodeError> {
                #encode_oid_check
                let __length_prefixed_label: &[u8] = match self {
                    #(Self::#variant_idents => #length_prefixed_labels,)*
                };
                __buf.extend_from_slice(__length_prefixed_label);
                ::core::result::Result::Ok(())
            }
        }
    })
}

#[proc_macro_derive(PgEnum, attributes(pg_enum))]
pub fn derive_pg_enum(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_pg_enum(&input) {
        Ok(expanded) => expanded.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

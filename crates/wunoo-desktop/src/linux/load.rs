//! Libraries that are loaded when they are needed, so that nothing has to be installed for the
//! rest to work.

/// Makes a `Lib` with these functions, from the first library of each kind that is there.
macro_rules! functions {
    ($($($lib:literal)|+ { $($name:ident($($a:ty),*) -> $r:ty;)* })*) => {
        pub struct Lib {
            $($(pub $name: unsafe extern "C" fn($($a),*) -> $r,)*)*
            _libs: Vec<libloading::Library>,
        }

        impl Lib {
            pub fn load() -> anyhow::Result<Self> {
                let mut libs = vec![];
                // SAFETY: well-known libraries, and the signatures are those of their headers.
                unsafe {
                    $(
                        let names = [$($lib),+];
                        let lib = names.iter().find_map(|n| libloading::Library::new(n).ok());
                        let lib = anyhow::Context::with_context(lib, || format!("there is no {}", names[0]))?;
                        $(let $name = *lib.get(concat!(stringify!($name), "\0").as_bytes())?;)*
                        libs.push(lib);
                    )*
                    Ok(Self { $($($name,)*)* _libs: libs })
                }
            }
        }
    };
}

pub(super) use functions;

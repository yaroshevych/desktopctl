use desktop_core::{
    error::AppError,
    protocol::{Command, ResponseEnvelope},
};
use std::time::{SystemTime, UNIX_EPOCH};

mod elements;
mod generic;
mod hints;
mod menu;
mod render;
mod sections;
mod tokenize;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use elements::*;
#[allow(unused_imports)]
pub(crate) use generic::*;
#[allow(unused_imports)]
pub(crate) use hints::*;
#[allow(unused_imports)]
pub(crate) use menu::*;
#[allow(unused_imports)]
pub(crate) use render::*;
#[allow(unused_imports)]
pub(crate) use sections::*;
#[allow(unused_imports)]
pub(crate) use tokenize::*;

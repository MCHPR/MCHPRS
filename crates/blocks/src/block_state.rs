use crate::blocks::Block;
use std::fmt;

impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.get_name())?;
        let properties = self.properties();
        for (idx, (name, value)) in properties.iter().enumerate() {
            let separator = if idx == 0 { '[' } else { ',' };
            write!(f, "{separator}{name}={value}")?;
        }
        if !properties.is_empty() {
            f.write_str("]")?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct BlockState<'a> {
    pub name: &'a str,
    pub properties: Vec<(&'a str, &'a str)>,
}

#[derive(Debug)]
pub enum BlockStateError<'a> {
    Malformed,
    DuplicateProperty(&'a str),
}

impl fmt::Display for BlockStateError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BlockStateError::Malformed => f.write_str("malformed block state"),
            BlockStateError::DuplicateProperty(name) => write!(f, "duplicate property: {name}"),
        }
    }
}

impl<'a> BlockState<'a> {
    pub fn parse(text: &'a str) -> Result<Self, BlockStateError<'a>> {
        let (name, property_list) = match text.split_once('[') {
            Some((name, rest)) => (
                name,
                rest.strip_suffix(']').ok_or(BlockStateError::Malformed)?,
            ),
            None => (text, ""),
        };
        if !is_block_name(name) {
            return Err(BlockStateError::Malformed);
        }
        let mut properties = Vec::new();
        if !property_list.is_empty() {
            for property in property_list.split(',') {
                let (name, value) = property.split_once('=').ok_or(BlockStateError::Malformed)?;
                if !is_made_of(name, is_property_char) || !is_made_of(value, is_value_char) {
                    return Err(BlockStateError::Malformed);
                }
                if properties.iter().any(|(seen, _)| *seen == name) {
                    return Err(BlockStateError::DuplicateProperty(name));
                }
                properties.push((name, value));
            }
        }
        Ok(BlockState { name, properties })
    }

    pub fn default_block(&self) -> Option<Block> {
        if self.name.contains(':') {
            Block::from_name(self.name)
        } else {
            Block::from_name(&format!("minecraft:{}", self.name))
        }
    }
}

fn is_block_name(name: &str) -> bool {
    let (namespace, path) = name.split_once(':').unwrap_or(("minecraft", name));
    name.chars().all(is_name_char)
        && !namespace.is_empty()
        && !namespace.contains('/')
        && !path.is_empty()
        && !path.contains(':')
}

fn is_made_of(text: &str, is_allowed: fn(char) -> bool) -> bool {
    !text.is_empty() && text.chars().all(is_allowed)
}

fn is_name_char(ch: char) -> bool {
    is_value_char(ch) || matches!(ch, '/' | ':')
}

fn is_property_char(ch: char) -> bool {
    ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_'
}

fn is_value_char(ch: char) -> bool {
    is_property_char(ch) || matches!(ch, '.' | '-')
}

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

use crate::{
    shell::{fail, io::Status},
    task, time,
};

pub fn sleep(args: &[&str]) -> Status {
    let [secs] = args else {
        fail!("usage: sleep <seconds>");
    };
    let Ok(secs) = secs.parse::<u64>() else {
        fail!("sleep: invalid number: {}", secs);
    };
    task::sleep(secs.saturating_mul(time::TICKS_PER_SECOND));
    Ok(())
}

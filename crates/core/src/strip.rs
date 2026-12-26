//! Chains of addressable LEDs, WS2812B or "NeoPixel".

/// Below this their chips do not work.
pub const LEAST_VOLTS: f32 = 3.5;
/// Amps of each LED for its chip, and more for each colour at full brightness.
const CHIP: f64 = 0.001;
const COLOUR: f64 = 0.02;

/// Remembers what was sent on a pin until the circuit takes it. Something shorter only
/// changes the first LEDs of what came before it.
pub fn keep(all: &mut Vec<(u8, Vec<u8>)>, gpio: u8, data: Vec<u8>) {
    match all.iter_mut().find(|x| x.0 == gpio) {
        Some((_, old)) if old.len() > data.len() => old[..data.len()].copy_from_slice(&data),
        Some((_, old)) => *old = data,
        None => all.push((gpio, data)),
    }
}

/// The first LED takes the first three bytes, green before red, and so on.
/// What is left goes on to the next strip.
pub fn take<'a>(colours: &mut [u32], data: &'a [u8]) -> &'a [u8] {
    let mut rest = data;
    for c in colours {
        let Some((grb, more)) = rest.split_first_chunk::<3>() else { return &[] };
        *c = u32::from_be_bytes([0, grb[1], grb[0], grb[2]]);
        rest = more;
    }
    rest
}

fn sum(colours: &[u32]) -> u32 {
    colours.iter().map(|c| (c >> 16 & 255) + (c >> 8 & 255) + (c & 255)).sum()
}

/// Amps at 5 V.
pub fn amps(colours: &[u32]) -> f64 {
    colours.len() as f64 * CHIP + f64::from(sum(colours)) / 255. * COLOUR
}

/// Brightness from 0 to 1, over all LEDs.
pub fn level(colours: &[u32]) -> f32 {
    sum(colours) as f32 / (colours.len().max(1) * 765) as f32
}

/// In words, with LEDs that are alike in a row as one: `2 #ff0000, 6 off`.
pub fn words(colours: &[u32]) -> String {
    let runs: Vec<_> = colours.chunk_by(|a, b| a == b).collect();
    let mut out: Vec<String> = runs.iter().take(16)
        .map(|r| if r[0] == 0 { format!("{} off", r.len()) } else { format!("{} #{:06x}", r.len(), r[0]) }).collect();
    if runs.len() > 16 {
        out.push(format!("and {} more", runs[16..].iter().map(|r| r.len()).sum::<usize>()));
    }
    out.join(", ")
}

/// How many LEDs a drawing puts in each row.
pub fn columns(leds: usize) -> usize {
    if leds <= 16 { leds.max(1) } else if leds <= 64 { 16 } else { 24 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_go_down_the_chain() {
        let mut two = [0; 2];
        let rest = take(&mut two, &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!((two, rest), ([0x020103, 0x050406], &[7, 8, 9][..]));
        assert!(take(&mut two, &[9, 9]).is_empty());
        assert_eq!(two, [0x020103, 0x050406], "too little for one LED changes nothing");
        assert_eq!(words(&[0xff0000, 0xff0000, 0, 0, 0]), "2 #ff0000, 3 off");
        assert!((amps(&[0xffffff; 60]) - 3.66).abs() < 1e-9);
    }

    #[test]
    fn a_short_message_keeps_the_rest_of_a_long_one() {
        let mut all = Vec::new();
        keep(&mut all, 5, vec![1, 1, 1, 2, 2, 2]);
        keep(&mut all, 5, vec![3, 3, 3]);
        keep(&mut all, 6, vec![4]);
        assert_eq!(all, [(5, vec![3, 3, 3, 2, 2, 2]), (6, vec![4])]);
    }
}

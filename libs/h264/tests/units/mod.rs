/// The units of a stream, each after a start code: a 1 after two zeros.
pub fn units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 2;
        }
        i += 1;
    }
    let ends = starts.iter().skip(1).map(|s| s - 3).chain([data.len()]);
    let units = starts.iter().zip(ends).map(|(&s, end)| &data[s..end]);
    // Zeros after a unit are not of it.
    let len = |u: &[u8]| u.iter().rposition(|&b| b != 0).map_or(0, |n| n + 1);
    units.map(|u| &u[..len(u)]).collect()
}

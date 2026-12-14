fn main() {
    var values: i32[>..] = [];
    for i in 0..5000 {
        values.push(((i * 7919 + 104729) % 100003) as i32);
    }
    for i in 0..5000 {
        var j = 0;
        while j < values.len - i - 1 {
            if values[j] > values[j + 1] {
                let t = values[j];
                values[j] = values[j + 1];
                values[j + 1] = t;
            }
            j += 1;
        }
    }
    print(values[0]);
    print(values[values.len - 1]);
}

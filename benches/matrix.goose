fn main() {
    var a: i32[>..] = [0; 16384];
    var b: i32[>..] = [0; 16384];
    var c: i32[>..] = [0; 16384];
    for i in 0..128 {
        for j in 0..128 {
            a[i * 128 + j] = (i + j) as i32;
            b[i * 128 + j] = (i - j) as i32;
        }
    }
    for i in 0..128 {
        for k in 0..128 {
            let aik = a[i * 128 + k];
            for j in 0..128 {
                c[i * 128 + j] += aik * b[k * 128 + j];
            }
        }
    }
    print(c[0]);
    print(c[8191]);
}

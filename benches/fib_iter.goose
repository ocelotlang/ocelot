fn main() {
    var a: i64 = 0;
    var b: i64 = 1;
    var i: i64 = 0;
    while i < 10000000 {
        let t = a + b;
        a = b;
        b = t;
        i += 1;
    }
    print(a);
}

fn fact(n: i64) -> i64 {
    var r: i64 = 1;
    for i in 2..n + 1 { r *= i; }
    return r;
}

fn main() {
    print(fact(12));
}

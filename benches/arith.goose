fn main() {
    var sum: i64 = 0;
    for i in 1..10000000 {
        sum += (i * 7919) / 17 + (i * 3571) % 997;
    }
    print(sum);
}

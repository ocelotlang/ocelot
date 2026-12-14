fn main() {
    var count = 0;
    for n in 2..100000 {
        var prime = true;
        for d in 2..n {
            if d * d > n { break; }
            if n % d == 0 {
                prime = false;
                break;
            }
        }
        if prime { count += 1; }
    }
    print(count);
}

fn main() {
    var sieve = [1; 1000001];
    sieve[0] = 0;
    sieve[1] = 0;
    var i = 2;
    while i * i <= 1000000 {
        if sieve[i] != 0 {
            var j = i * i;
            while j <= 1000000 {
                sieve[j] = 0;
                j += i;
            }
        }
        i += 1;
    }
    var count = 0;
    for k in 2..1000001 {
        if sieve[k] != 0 { count += 1; }
    }
    print(count);
}

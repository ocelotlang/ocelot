fn main() {
    mut count := 0
    for n in 2 .. 100_000 {
        mut prime := true
        for d in 2 .. n {
            if d * d > n { break }
            if n % d == 0 {
                prime = false
                break
            }
        }
        if prime { count++ }
    }
    println(count)
}

fn main() {
    var total = 0;
    for y in 0..400 {
        for x in 0..400 {
            let cr = (x as f64 - 200.0) / 100.0;
            let ci = (y as f64 - 200.0) / 100.0;
            var zr = 0.0;
            var zi = 0.0;
            var iter = 0;
            while iter < 100 {
                let zr2 = zr * zr;
                let zi2 = zi * zi;
                if zr2 + zi2 > 4.0 { break; }
                zi = 2.0 * zr * zi + ci;
                zr = zr2 - zi2 + cr;
                iter += 1;
            }
            total += iter;
        }
    }
    print(total);
}

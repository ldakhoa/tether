import UIKit

/// A deterministic local quote feed. All gestures and scroll physics go through UIKit.
final class CryptoBenchmark: UIViewController, UIScrollViewDelegate {
    /// Only the signed benchmark copy contains the probe and its socket directory.
    static func load() -> CryptoBenchmark? {
        guard ProcessInfo.processInfo.arguments.contains("crypto"),
              let directory = Bundle.main.url(forResource: "BenchmarkDirectory", withExtension: "txt"),
              let folder = try? String(contentsOf: directory, encoding: .utf8),
              let bundle = Bundle.main.bundleIdentifier else { return nil }
        setenv("TETHER_VIEWPROBE_DIR", folder, 1)
        setenv("TETHER_VIEWPROBE_BUNDLE_ID", bundle, 1)
        let library = Bundle.main.bundleURL.appendingPathComponent("TetherViewProbe.dylib")
        guard dlopen(library.path, RTLD_NOW) != nil else { return nil }
        return CryptoBenchmark()
    }

    private let symbols = ["BTC", "ETH", "SOL", "XRP", "ADA", "AVAX", "LINK", "DOT", "LTC", "ATOM",
                           "UNI", "BCH", "NEAR", "ICP", "AAVE", "SUI", "TON", "TRX", "FIL", "OP"]
    private let bases = [67412.0, 3521, 147, 2.62, 0.74, 34, 15, 7, 98, 8, 9, 417, 5, 12, 258, 3, 6, 0.2, 4, 2]
    private let green = UIColor(red: 0.25, green: 0.91, blue: 0.73, alpha: 1)
    private let red = UIColor(red: 1, green: 0.37, blue: 0.47, alpha: 1)
    private let muted = UIColor(red: 0.59, green: 0.65, blue: 0.74, alpha: 1)
    private let ink = UIColor(red: 0.035, green: 0.055, blue: 0.10, alpha: 1)
    private let slate = UIColor(red: 0.095, green: 0.14, blue: 0.20, alpha: 1)
    private let list = UIScrollView()
    private var candles: [UIView] = []
    private var intervals: [UILabel] = []
    private var rows: [(row: UIView, price: UILabel, change: UILabel, chart: UIImageView)] = []
    private var pair = UILabel(), price = UILabel(), gain = UILabel()
    private let strip = UIView()
    private var selected = 0, interval = 0, tick = 0
    private var lastQuote = 0.0
    private var link: CADisplayLink?
    private var pendingDrag = false

    override var prefersStatusBarHidden: Bool { true }

    @discardableResult
    private func label(_ parent: UIView, _ text: String, _ frame: CGRect, _ size: CGFloat,
                       _ color: UIColor, _ alignment: NSTextAlignment = .left) -> UILabel {
        let label = UILabel(frame: frame)
        label.font = .monospacedDigitSystemFont(ofSize: size, weight: .semibold)
        label.textColor = color
        label.textAlignment = alignment
        label.text = text
        parent.addSubview(label)
        return label
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = ink
        let w = view.bounds.width, h = view.bounds.height
        pair = label(view, "", CGRect(x: 20, y: h * 0.064, width: w / 2, height: 26), 19, .white)
        label(view, "●  SIMULATED", CGRect(x: w / 2, y: h * 0.064, width: w / 2 - 20, height: 26), 11, green, .right)
        price = label(view, "", CGRect(x: 20, y: h * 0.1, width: w * 0.62, height: 46), 34, .white)
        gain = label(view, "", CGRect(x: w * 0.64, y: h * 0.1, width: w * 0.36 - 20, height: 46), 17, green, .right)

        // One narrow marker carries quote time, interaction time, action and rounded scroll offset.
        strip.frame = CGRect(x: w * 0.05, y: h * 0.18 - 4, width: w * 0.9, height: 8)
        view.addSubview(strip)
        for i in 0..<64 {
            let cell = UIView(frame: CGRect(x: CGFloat(i) * strip.bounds.width / 64, y: 0,
                                            width: strip.bounds.width / 64, height: 8))
            cell.backgroundColor = slate
            strip.addSubview(cell)
        }
        let plot = UIView(frame: CGRect(x: 0, y: h * 0.205, width: w, height: h * 0.15))
        view.addSubview(plot)
        for i in 0...4 {
            let rule = UIView(frame: CGRect(x: 20, y: (plot.bounds.height - 1) * CGFloat(i) / 4, width: w - 40, height: 1))
            rule.backgroundColor = slate
            plot.addSubview(rule)
        }
        let step = w * 0.9 / 24
        for i in 0..<24 {
            let candle = UIView(frame: CGRect(x: w * 0.05 + step * CGFloat(i), y: 0, width: step, height: h * 0.054))
            let wick = UIView(frame: CGRect(x: step / 2 - 1, y: 0, width: 2, height: candle.bounds.height))
            let body = UIView(frame: candle.bounds.insetBy(dx: step * 0.18, dy: CGFloat(6 + i * 5 % 12)))
            body.layer.cornerRadius = 2
            candle.addSubview(wick)
            candle.addSubview(body)
            view.addSubview(candle)
            candles.append(candle)
        }
        for (i, title) in ["1m", "5m", "1h", "1d"].enumerated() {
            let frame = CGRect(x: w * (0.05 + CGFloat(i) * 0.225), y: h * 0.367, width: w * 0.225, height: h * 0.045)
            let button = label(view, title, frame, 15, muted, .center)
            button.layer.cornerRadius = 10
            button.clipsToBounds = true
            button.tag = i
            button.isUserInteractionEnabled = true
            button.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(changeInterval)))
            intervals.append(button)
        }
        label(view, "Watchlist", CGRect(x: 20, y: h * 0.432, width: w / 2, height: 28), 21, .white)
        label(view, "PRICE  /  24H", CGRect(x: w / 2, y: h * 0.432, width: w / 2 - 20, height: 28), 11, muted, .right)

        list.frame = CGRect(x: 0, y: h * 0.48, width: w, height: h * 0.49)
        list.showsVerticalScrollIndicator = false
        list.showsHorizontalScrollIndicator = false
        list.contentInsetAdjustmentBehavior = .never
        list.bounces = false
        list.delegate = self
        view.addSubview(list)
        let rh = h * 0.082
        list.contentSize = CGSize(width: w, height: rh * CGFloat(symbols.count))
        for (i, symbol) in symbols.enumerated() {
            let row = UIView(frame: CGRect(x: 0, y: CGFloat(i) * rh, width: w, height: rh))
            let badge = label(row, String(symbol.prefix(1)), CGRect(x: w * 0.05, y: rh / 2 - 17, width: 34, height: 34), 17, ink, .center)
            badge.backgroundColor = UIColor(hue: CGFloat((i * 137 + 34) % 360) / 360, saturation: 0.62, brightness: 1, alpha: 1)
            badge.layer.cornerRadius = 17
            badge.clipsToBounds = true
            label(row, symbol, CGRect(x: w * 0.05 + 46, y: 0, width: 60, height: rh), 16, .white)
            let chart = UIImageView(frame: CGRect(x: w * 0.35, y: rh / 2 - 17, width: w * 0.26, height: 34))
            row.addSubview(chart)
            let value = label(row, "", CGRect(x: w * 0.62, y: rh / 2 - 22, width: w * 0.33, height: 23), 16, .white, .right)
            let change = label(row, "", CGRect(x: w * 0.62, y: rh / 2 + 1, width: w * 0.33, height: 21), 14, green, .right)
            row.tag = i
            row.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(selectMarket)))
            list.addSubview(row)
            rows.append((row, value, change, chart))
        }
        updateSelection()
        updateQuotes()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        link = CADisplayLink(target: self, selector: #selector(refresh))
        link?.add(to: .main, forMode: .common)
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        link?.invalidate()
    }

    private func updateSelection() {
        pair.text = symbols[selected] + " / USD"
        for (i, button) in intervals.enumerated() {
            button.backgroundColor = interval == i ? green : slate
            button.textColor = interval == i ? ink : muted
        }
        for (i, entry) in rows.enumerated() { entry.row.backgroundColor = selected == i ? slate : ink }
        let h = view.bounds.height
        let start = CACurrentMediaTime()
        for (i, candle) in candles.enumerated() {
            let seed = Double(i + interval * 5 + selected * 3)
            let wave = sin(seed * 0.41) * 0.016 + sin(seed * 1.3) * 0.005
            candle.center.y = h * (0.252 + wave)
            let color = cos(seed * 1.1) > -0.2 ? green : red
            for part in candle.subviews { part.backgroundColor = color }
            let motion = CABasicAnimation(keyPath: "position.y")
            motion.fromValue = candle.center.y
            motion.toValue = candle.center.y + h * 0.055
            motion.duration = 0.52 + Double(i % 7) * 0.053
            motion.beginTime = start - Double(i) * 0.19
            motion.repeatCount = .infinity
            motion.autoreverses = true
            motion.timingFunction = CAMediaTimingFunction(name: .linear)
            candle.layer.add(motion, forKey: "quote")
        }
    }

    private func updateQuotes() {
        for (i, entry) in rows.enumerated() {
            guard i == selected || tick == 0 || (i + tick) % 4 == 0 else { continue }
            let phase = Double(tick) * 0.09 + Double(i * 7)
            let delta = cos(Double(i) * 1.74) * 4 + sin(phase) * 1.2
            let color = delta > 0 ? green : red
            let amount = bases[i] * (1 + delta / 100)
            let quote = String(format: amount > 100 ? "$%.2f" : "$%.4f", amount)
            let percent = String(format: "%+.2f%%", delta)
            if i == selected {
                price.text = quote
                gain.text = percent
                gain.textColor = color
            }
            guard tick == 0 || (i + tick) % 4 == 0 else { continue }
            entry.price.text = quote
            entry.change.text = percent
            entry.change.textColor = color
            let size = entry.chart.bounds.size
            entry.chart.image = UIGraphicsImageRenderer(size: size).image { _ in
                color.setStroke()
                let path = UIBezierPath()
                path.lineWidth = 2
                for p in 0...24 {
                    let x = Double(p), f = x * 0.5 + phase
                    let y = 17 - delta * (x - 12) * 0.15 + sin(f) * 5 + cos(f * 2.7) * 3
                    let point = CGPoint(x: x * size.width / 24, y: y)
                    if p == 0 { path.move(to: point) } else { path.addLine(to: point) }
                }
                path.stroke()
            }
        }
    }

    private func mark(_ value: Int, bits: Range<Int>) {
        for i in bits {
            strip.subviews[i].backgroundColor = (value >> (i - bits.lowerBound)) & 1 == 0 ? slate : muted
        }
    }

    private func record(_ action: Int) {
        mark(Int(CACurrentMediaTime() * 1000), bits: 24..<48)
        mark(action, bits: 48..<53)
    }

    @objc private func selectMarket(_ gesture: UITapGestureRecognizer) {
        selected = gesture.view!.tag
        record(selected + 1)
        updateSelection()
        updateQuotes()
    }

    @objc private func changeInterval(_ gesture: UITapGestureRecognizer) {
        interval = gesture.view!.tag
        record(21 + interval)
        updateSelection()
    }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { pendingDrag = true }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        if pendingDrag {
            pendingDrag = false
            record(31)
        }
        mark(Int(scrollView.contentOffset.y.rounded()), bits: 53..<64)
    }

    @objc private func refresh() {
        let now = CACurrentMediaTime()
        guard now - lastQuote >= 0.047 else { return }
        lastQuote = now
        tick += 1
        mark(Int(now * 1000), bits: 0..<24)
        updateQuotes()
    }
}

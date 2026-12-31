// Only the little pricing function in lakeside.html needs Swift. Compile it without an SDK.
// swiftc -target wasm32-unknown-none-wasm -parse-stdlib -parse-as-library -O \
//   -whole-module-optimization -module-name Rates -emit-object Rates.swift -o Rates.o
// wasm-ld --no-entry --export=total --strip-all Rates.o -o Rates.wasm
@_silgen_name("total")
public func total(_ rate: Builtin.Int32, _ nights: Builtin.Int32) -> Builtin.Int32 {
    Builtin.mul_Int32(rate, nights)
}

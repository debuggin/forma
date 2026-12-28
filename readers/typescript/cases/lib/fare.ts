export function price() { return 9 }
export default function sale() { return price() }
export interface Ticket { pay(): number }
export class Return implements Ticket {
    cost = 9
    pay() { return this.cost }
    get total() { return this.cost }
    set total(n: number) { this.cost = n }
    raise = () => { this.total++ }
}
export function pass(f: typeof price) { return f() }

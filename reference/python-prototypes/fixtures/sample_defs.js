const API_URL = "https://example.com";
let retries = 3;
var legacy = true;

class Widget {
    constructor(name) {
        this.name = name;
    }
    render() {
        return this.name;
    }
}

export async function fetchData(url) {
    const data = await get(url);
    return data;
}

const double = (x) => x * 2;
const greet = name => "hi " + name;

function plain() {
    let local = 1;
    return local;
}

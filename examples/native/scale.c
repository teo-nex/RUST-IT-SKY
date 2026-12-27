int scale(int x) { return x < 0 ? 0 : (x > 500 ? 1000 : x * 2); }
int main(void) { return scale(4); }

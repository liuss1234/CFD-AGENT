// X 轴圆管多块 O 形网格（坐标：m）。输入为单元数，不是节点数。
// 可调尺寸、核心半宽比例与细分数集中在此。0 < box < 1/Sqrt(2)。
L = 0.120;
R = 0.005;
box = 0.42;
nc = 6;
nr = 4;
nx = 40;

a = R * box;
b = R / Sqrt(2);
Point(1) = {0, -a, -a};
Point(2) = {0,  a, -a};
Point(3) = {0,  a,  a};
Point(4) = {0, -a,  a};
Point(5) = {0, -b, -b};
Point(6) = {0,  b, -b};
Point(7) = {0,  b,  b};
Point(8) = {0, -b,  b};
Point(9) = {0,  0,  0};
For i In {1:4}
  j = (i % 4) + 1;
  Line(i) = {i, j};
  Line(4+i) = {i, 4+i};
  Circle(8+i) = {4+i, 9, 4+j};
EndFor
Curve Loop(1) = {1, 2, 3, 4};
Plane Surface(1) = {1};
For i In {1:4}
  j = (i % 4) + 1;
  Curve Loop(i+1) = {4+i, 8+i, -(4+j), -i};
  Plane Surface(i+1) = {i+1};
EndFor
Transfinite Curve {1:4,9:12} = nc + 1;
Transfinite Curve {5:8} = nr + 1;
Transfinite Surface {1:5};
Recombine Surface {1:5};
// 五个共边四边形面统一挤出。每个块返回顶面、体、四个侧面，外圈第 2 个侧面为管壁。
out[] = Extrude {L, 0, 0} {Surface{1:5}; Layers{nx}; Recombine;};
Physical Surface("inlet") = {1:5};
Physical Surface("outlet") = {out[0],out[6],out[12],out[18],out[24]};
Physical Surface("Wall") = {out[9],out[15],out[21],out[27]};
Physical Volume("fluid_main") = {out[1],out[7],out[13],out[19],out[25]};
Mesh.MshFileVersion = 2.2;
Mesh.Binary = 0;
Mesh.ElementOrder = 1;
